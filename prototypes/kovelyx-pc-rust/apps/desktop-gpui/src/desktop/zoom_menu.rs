//! The actions of a card (`NuvioPosterZoomActionOverlay`): the pressed picture lifts off its row
//! and springs to the middle, the page behind darkens, and the title and the actions come in under
//! it. Choosing one sends the picture back first; a removal burns it away.
use super::{ash::Ash, motion, *};
use gpui::{
    AnyElement, Bounds, BoxShadow, Div, FocusHandle, FontWeight, Pixels, Role, SharedString, canvas, div,
    point, px, rgb, rgba, svg,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
};

const TEXT: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
const DANGER: u32 = 0xe36a8a;
const SCRIM: Duration = Duration::from_millis(260);
/// The menu follows the picture.
const MENU_DELAY: Duration = Duration::from_millis(60);
/// By then the picture has landed, less than a pixel off.
const LANDING: Duration = Duration::from_millis(400);
const AFTERGLOW: Duration = Duration::from_millis(300);

type Run = Rc<dyn Fn(&mut Player, &mut Context<Player>)>;

pub(super) struct Row {
    icon: &'static str,
    label: SharedString,
    danger: bool,
    burns: bool,
    run: Run,
}
impl Row {
    pub(super) fn new(
        icon: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
    ) -> Self {
        Self {
            icon,
            label: label.into(),
            danger: false,
            burns: false,
            run: Rc::new(run),
        }
    }
    pub(super) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    /// An action that takes the title away: its picture burns instead of going back.
    pub(super) fn burning(mut self) -> Self {
        self.burns = true;
        self.danger()
    }
}

/// The card a menu belongs to.
pub(super) struct Source {
    /// Tells the card from the others, so that it is not drawn twice.
    pub(super) key: String,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) radius: f32,
    /// Its artwork, for the ash and, when it `fills` the card, for the picture.
    pub(super) art: Option<String>,
    pub(super) fills: bool,
    /// What the card draws besides, at this size.
    pub(super) cover: Rc<dyn Fn(f32, f32) -> Vec<AnyElement>>,
}

#[derive(Clone)]
enum Phase {
    Open,
    /// Back to the card from this much of the way, and then the action.
    Closing {
        since: Instant,
        from: f32,
        run: Option<Run>,
    },
    Burning {
        since: Instant,
        ash: Rc<Ash>,
    },
}

pub(super) struct ZoomMenu {
    source: Source,
    title: String,
    subtitle: String,
    rows: Vec<Row>,
    owner: (std::sync::Weak<nuvio_storage::Database>, i32),
    opened: Instant,
    phase: Phase,
    focus: OnceCell<Vec<FocusHandle>>,
    /// What had the keyboard before, once the first action has taken it.
    before: RefCell<Option<Option<FocusHandle>>>,
}

/// A spring that never overshoots, `frequency` being the root of its stiffness.
fn settle(elapsed: Duration, frequency: f32) -> f32 {
    let t = elapsed.as_secs_f32() * frequency;
    1. - (1. + t) * (-t).exp()
}
/// `spring(420, 0.8)`, which overshoots a little.
fn bounce(elapsed: Duration) -> f32 {
    let t = elapsed.as_secs_f32();
    let frequency = 420_f32.sqrt();
    let damped = frequency * 0.6;
    let (sine, cosine) = (damped * t).sin_cos();
    1. - (-0.8 * frequency * t).exp() * (cosine + 0.8 / 0.6 * sine)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    zoom: f32,
    scrim: f32,
    menu: f32,
    moving: bool,
}
impl ZoomMenu {
    fn pose(&self, now: Instant, still: bool) -> Pose {
        let since = |then: Instant| now.saturating_duration_since(then);
        let emphasized = |t: f32| motion::bezier(0.2, 0., 0., 1., t);
        let part = |elapsed: Duration, length: Duration| elapsed.as_secs_f32() / length.as_secs_f32();
        match &self.phase {
            Phase::Open if still => Pose {
                zoom: 1.,
                scrim: 1.,
                menu: 1.,
                moving: false,
            },
            Phase::Open => {
                let elapsed = since(self.opened);
                Pose {
                    zoom: settle(elapsed, 340_f32.sqrt()),
                    scrim: emphasized(part(elapsed, SCRIM)),
                    menu: bounce(elapsed.saturating_sub(MENU_DELAY)),
                    moving: elapsed < Duration::from_millis(900),
                }
            }
            Phase::Closing {
                since: start, from, ..
            } => {
                let elapsed = since(*start);
                let left = 1. - settle(elapsed, 460_f32.sqrt());
                let later = elapsed.saturating_sub(Duration::from_millis(80));
                Pose {
                    zoom: from * left,
                    scrim: 1. - emphasized(part(later, SCRIM)),
                    menu: from * (1. - motion::standard(part(elapsed, Duration::from_millis(140)))),
                    moving: true,
                }
            }
            Phase::Burning { since: start, .. } => {
                let elapsed = since(*start);
                Pose {
                    zoom: 1.,
                    scrim: 1. - emphasized(part(elapsed.saturating_sub(super::ash::LENGTH), AFTERGLOW)),
                    menu: 1. - motion::standard(part(elapsed, Duration::from_millis(160))),
                    moving: true,
                }
            }
        }
    }
    /// Whether this card is the one that was lifted, and so leaves its place empty.
    pub(super) fn lifts(&self, key: &str) -> bool {
        self.source.key == key
    }
}

struct Placement {
    picture: Bounds<Pixels>,
    menu: f32,
}
/// The picture keeps its shape, within 44 % of the height; it, the title and the actions stand in
/// the middle together.
fn placement(source: Bounds<Pixels>, below: f32, width: f32, height: f32) -> Placement {
    let (w, h) = (
        f32::from(source.size.width).max(1.),
        f32::from(source.size.height).max(1.),
    );
    let aspect = w / h;
    let widest = width * if aspect >= 1. { 0.8 } else { 0.6 };
    let tall = (widest / aspect).min(height * 0.44);
    let top = ((height - tall - below) / 2.).max(0.);
    Placement {
        picture: Bounds::new(
            point(px((width - tall * aspect) / 2.), px(top)),
            gpui::size(px(tall * aspect), px(tall)),
        ),
        menu: 280_f32.min(width - 48.).max(60.),
    }
}

pub(super) fn overlay(a: &Desktop, window: &mut Window, cx: &mut Context<Player>) -> Option<AnyElement> {
    let menu = a.zoom.as_ref()?;
    let data = a.data.as_ref()?;
    if menu.owner.1 != data.profile || !menu.owner.0.ptr_eq(&Arc::downgrade(&data.db)) {
        return None;
    }
    let focus = menu.focus.get_or_init(|| {
        menu.rows
            .iter()
            .map(|_| cx.focus_handle().tab_index(0).tab_stop(true))
            .collect()
    });
    if menu.before.borrow().is_none() {
        *menu.before.borrow_mut() = Some(window.focused(cx));
        if let Some(first) = focus.first() {
            first.focus(window, cx);
        }
    }
    let pose = menu.pose(cx.background_executor().now(), cx.reduce_motion());
    let viewport = crate::title_bar::room(window);
    let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
    let has_subtitle = !menu.subtitle.trim().is_empty();
    let row_height = 32. + lines::height(16.2, 23.76);
    // `titleMedium` on two lines at most.
    let wraps = details::lines(&menu.title, width * 0.8 - 24., 17.28, cx) > 1;
    let title = lines::height(17.28, 25.92) + if wraps { 25.92 } else { 0. };
    let subtitle = 4. + lines::height(15.12, 21.6);
    let below =
        18. + title + if has_subtitle { subtitle } else { 0. } + 14. + row_height * menu.rows.len() as f32;
    let place = placement(menu.source.bounds, below, width, height);
    let mix = |from: Pixels, to: Pixels| from + (to - from) * pose.zoom;
    let (from, to) = (menu.source.bounds, place.picture);
    let picture = Bounds::new(
        point(mix(from.left(), to.left()), mix(from.top(), to.top())),
        gpui::size(
            mix(from.size.width, to.size.width),
            mix(from.size.height, to.size.height),
        ),
    );
    let (w, h) = (f32::from(picture.size.width), f32::from(picture.size.height));
    let radius = menu.source.radius * w / f32::from(from.size.width).max(1.);
    let shown = pose.menu.clamp(0., 1.);
    let active = matches!(menu.phase, Phase::Open);
    let palette = shell::colors(a);

    let lifted = if let Phase::Burning { since, ash } = &menu.phase {
        let progress =
            motion::standard((since.elapsed().as_secs_f32() / super::ash::LENGTH.as_secs_f32()).min(1.));
        let ash = ash.clone();
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| ash.paint(bounds, px(radius), progress, window),
        )
        .size_full()
        .into_any_element()
    } else {
        let elevation = 24. * pose.zoom.clamp(0., 1.);
        div()
            .size_full()
            .relative()
            .rounded(px(radius))
            .bg(rgb(palette.background_card.to_rgb_u32()))
            .shadow(vec![BoxShadow {
                color: rgba(0x00000066).into(),
                offset: point(px(0.), px(elevation / 2.)),
                blur_radius: px(elevation),
                spread_radius: px(0.),
                inset: false,
            }])
            .children(
                data.images
                    .clone()
                    .zip(menu.source.art.clone().filter(|_| menu.source.fills))
                    .map(|(cache, url)| a.card_art().panel(cache, url, 384, radius).absolute().inset_0()),
            )
            .children((menu.source.cover)(w, h))
            .into_any_element()
    };
    let heading = div()
        .absolute()
        .top(to.bottom() + px(18. + (1. - shown) * 10.))
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .opacity(shown)
        .child(
            div()
                .max_w(px(width * 0.8))
                .px(px(12.))
                .text_center()
                .line_clamp(2)
                .lines(17.28, 25.92)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT))
                .child(menu.title.clone()),
        )
        .when(has_subtitle, |heading| {
            heading.child(
                div()
                    .max_w(px(width * 0.8))
                    .px(px(12.))
                    .truncate()
                    .lines(15.12, 21.6)
                    .text_color(rgb(MUTED))
                    .child(menu.subtitle.clone()),
            )
        });
    let count = menu.rows.len();
    let order: Vec<_> = focus.clone();
    let scale = 0.62 + 0.38 * pose.menu;
    let mut panel = div()
        .id("zoom-menu")
        .role(Role::Menu)
        .occlude()
        .absolute()
        .top(to.bottom() + px(below - 18. - row_height * count as f32 + 18.))
        .left(px((width - place.menu * scale) / 2.))
        .w(px(place.menu * scale))
        .max_h(px((height - f32::from(to.bottom()) - 90.).max(row_height)))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .rounded(px(20.))
        .bg(rgb(palette.background_elevated.to_rgb_u32()))
        .opacity(shown)
        .on_key_down(cx.listener(move |_, event: &gpui::KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            let back = key == "up" || key == "tab" && event.keystroke.modifiers.shift;
            if !back && !matches!(key, "down" | "tab") {
                return;
            }
            let at = order.iter().position(|f| f.is_focused(window)).unwrap_or(0);
            order[(at + if back { count - 1 } else { 1 }) % count].focus(window, cx);
            cx.stop_propagation();
            cx.notify();
        }));
    for (i, row) in menu.rows.iter().enumerate() {
        let late = i as f32 * 0.07;
        let share = ((shown - late) / (1. - late)).clamp(0., 1.);
        let ink = if row.danger { DANGER } else { TEXT };
        panel = panel.child(
            div()
                .id(("zoom-row", i))
                .role(Role::MenuItem)
                .aria_label(row.label.clone())
                .track_focus(&focus[i])
                .relative()
                .h(px(row_height * scale.max(0.01)))
                .px(px(18.))
                .flex()
                .items_center()
                .gap(px(12.))
                .when(i > 0, |r| r.border_t(px(0.5)).border_color(rgba(TEXT << 8 | 20)))
                .when(i == 0, |r| r.rounded_t(px(20.)))
                .when(i + 1 == count, |r| r.rounded_b(px(20.)))
                .opacity(share)
                .text_color(rgb(ink))
                .text_size(px(16.2 * scale))
                .line_height(px(23.76 * scale))
                .font_weight(FontWeight::MEDIUM)
                .when(active, |r| {
                    r.cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff12)))
                        .focus_visible(|s| s.bg(rgba(0xffffff12)))
                })
                .on_key_down(cx.listener(move |v, event: &gpui::KeyDownEvent, _, cx| {
                    if !event.is_held && matches!(event.keystroke.key.as_str(), "enter" | "space") {
                        v.choose_zoom_row(i, cx);
                        cx.stop_propagation();
                    }
                }))
                .on_click(cx.listener(move |v, _, _, cx| v.choose_zoom_row(i, cx)))
                .child(test_mark(row.icon))
                .child(div().flex_1().min_w_0().truncate().child(row.label.clone()))
                .child(
                    svg()
                        .path(row.icon)
                        .flex_none()
                        .size(px(20. * scale))
                        .text_color(rgb(ink)),
                ),
        );
    }
    Some(
        div()
            .id("zoom-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .id("zoom-scrim")
                    .absolute()
                    .inset_0()
                    // The release also blurs the page behind, which this renderer cannot do.
                    .bg(rgba((pose.scrim.clamp(0., 1.) * 158.) as u32))
                    .on_click(cx.listener(|v, _, _, cx| v.close_zoom_menu(cx)))
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(|v, _, _, cx| v.close_zoom_menu(cx)),
                    ),
            )
            .children(motion::next_frame(pose.moving))
            .child(heading)
            .child(panel)
            .child(
                div()
                    .absolute()
                    .left(picture.left())
                    .top(picture.top())
                    .w(picture.size.width)
                    .h(picture.size.height)
                    .child(lifted),
            )
            .into_any_element(),
    )
}

/// What holds a press long enough to open the menu of the card under it.
pub(super) struct Hold {
    token: Rc<()>,
    origin: gpui::Point<Pixels>,
}

const HOLD: Duration = Duration::from_millis(500);
const SLOP: f32 = 8.;

/// Opens a card's menu on a right click, on a press held for half a second and from the keyboard.
/// `open` gets the bounds that `measured` last saw.
pub(super) fn opens(
    card: gpui::Stateful<Div>,
    measured: Rc<Cell<Option<Bounds<Pixels>>>>,
    open: impl Fn(&mut Player, Bounds<Pixels>, &mut Context<Player>) + 'static,
    cx: &Context<Player>,
) -> gpui::Stateful<Div> {
    let open = move |v: &mut Player, _: &mut Window, cx: &mut Context<Player>| {
        if v.app().zoom.is_none()
            && let Some(bounds) = measured.get()
        {
            v.app().preview.clear();
            open(v, bounds, cx);
            cx.notify();
        }
    };
    held(card, open, cx)
}

/// What a right click does, a press held for half a second and the menu key.
pub(super) fn held(
    card: gpui::Stateful<Div>,
    run: impl Fn(&mut Player, &mut Window, &mut Context<Player>) + 'static,
    cx: &Context<Player>,
) -> gpui::Stateful<Div> {
    use gpui::MouseButton;
    let run = Rc::new(run);
    let (held, typed, clicked) = (run.clone(), run.clone(), run);
    card.on_mouse_down(
        MouseButton::Right,
        cx.listener(move |v, _, window, cx| {
            clicked(v, window, cx);
            cx.stop_propagation();
        }),
    )
    .on_mouse_down(
        MouseButton::Left,
        cx.listener(move |v, event: &gpui::MouseDownEvent, window, cx| {
            let token = Rc::new(());
            v.app().hold = Some(Hold {
                token: token.clone(),
                origin: event.position,
            });
            let held = held.clone();
            let drags = super::drag_scroll::drags();
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(HOLD).await;
                let _ = this.update_in(cx, |v, window, cx| {
                    let Some(a) = v.desktop.as_mut() else { return };
                    let holding = a
                        .hold
                        .as_ref()
                        .is_some_and(|hold| Rc::ptr_eq(&hold.token, &token));
                    if holding && drags == super::drag_scroll::drags() {
                        a.hold = None;
                        held(v, window, cx);
                    }
                });
            })
            .detach();
        }),
    )
    .on_mouse_up(MouseButton::Left, cx.listener(|v, _, _, _| v.app().hold = None))
    .on_mouse_up_out(MouseButton::Left, cx.listener(|v, _, _, _| v.app().hold = None))
    .on_mouse_move(cx.listener(|v, event: &gpui::MouseMoveEvent, _, _| {
        let a = v.app();
        if a.hold.as_ref().is_some_and(|hold| {
            let moved = event.position - hold.origin;
            f32::from(moved.x).hypot(f32::from(moved.y)) > SLOP
        }) {
            a.hold = None;
        }
    }))
    .on_key_down(cx.listener(move |v, event: &gpui::KeyDownEvent, window, cx| {
        let key = event.keystroke.key.as_str();
        if matches!(key, "menu" | "contextmenu") || key == "f10" && event.keystroke.modifiers.shift {
            typed(v, window, cx);
            cx.stop_propagation();
        }
    }))
}

impl Player {
    pub(super) fn open_zoom_menu(
        &mut self,
        source: Source,
        title: String,
        subtitle: String,
        rows: Vec<Row>,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.as_ref() else { return };
        a.zoom = Some(ZoomMenu {
            source,
            title,
            subtitle,
            rows,
            owner: (Arc::downgrade(&data.db), data.profile),
            opened: cx.background_executor().now(),
            phase: Phase::Open,
            focus: OnceCell::new(),
            before: RefCell::new(None),
        });
        cx.notify();
    }

    /// Sends the picture back to its card.
    pub(super) fn close_zoom_menu(&mut self, cx: &mut Context<Self>) {
        self.leave_zoom_menu(None, cx);
    }

    fn leave_zoom_menu(&mut self, run: Option<Run>, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let still = cx.reduce_motion();
        let Some(menu) = self
            .app()
            .zoom
            .as_mut()
            .filter(|m| matches!(m.phase, Phase::Open))
        else {
            return;
        };
        let from = menu.pose(now, still).zoom;
        menu.phase = Phase::Closing {
            since: now,
            from,
            run,
        };
        let wait = if still { Duration::ZERO } else { LANDING };
        self.end_zoom_menu(wait, cx);
    }

    fn end_zoom_menu(&mut self, wait: Duration, cx: &mut Context<Self>) {
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let Some(ended) = a.zoom.take() else { return };
                a.focus_return = ended.before.into_inner().flatten();
                cx.notify();
                if let Phase::Closing { run: Some(run), .. } = ended.phase {
                    run(v, cx);
                }
            });
        })
        .detach();
    }

    fn choose_zoom_row(&mut self, index: usize, cx: &mut Context<Self>) {
        let still = cx.reduce_motion();
        let a = self.app();
        let Some(menu) = a.zoom.as_mut().filter(|m| matches!(m.phase, Phase::Open)) else {
            return;
        };
        let row = &menu.rows[index];
        let run = row.run.clone();
        let bounds = menu.source.bounds;
        let ash = (row.burns && !still)
            .then(|| {
                let image = a.artwork.decoded(menu.source.art.as_deref()?)?;
                let ratio = f32::from(bounds.size.height) / f32::from(bounds.size.width).max(1.);
                Ash::new(image, ratio, services::now() as u32)
            })
            .flatten();
        let Some(ash) = ash else {
            return self.leave_zoom_menu(Some(run), cx);
        };
        menu.phase = Phase::Burning {
            since: Instant::now(),
            ash: Rc::new(ash),
        };
        run(self, cx);
        self.end_zoom_menu(super::ash::LENGTH + AFTERGLOW, cx);
    }
}

/// Fills the cell with where its parent is, frame by frame.
pub(super) fn measure(into: Rc<Cell<Option<Bounds<Pixels>>>>) -> AnyElement {
    canvas(move |bounds, _, _| into.set(Some(bounds)), |_, (), _, _| {})
        .absolute()
        .inset_0()
        .into_any_element()
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    static TEST_ROWS: RefCell<std::collections::BTreeMap<&'static str, Bounds<Pixels>>> =
        const { RefCell::new(std::collections::BTreeMap::new()) };
}
/// Where the action with this icon was drawn last.
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn test_row(icon: &str) -> Option<Bounds<Pixels>> {
    TEST_ROWS.with_borrow(|rows| rows.get(icon).copied())
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
fn test_mark(icon: &'static str) -> impl gpui::IntoElement {
    canvas(
        move |bounds, _, _| TEST_ROWS.with_borrow_mut(|rows| rows.insert(icon, bounds)),
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
#[cfg(not(all(test, feature = "offscreen-fixtures", target_os = "linux")))]
fn test_mark(_: &'static str) -> gpui::Empty {
    gpui::Empty
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_lifted_picture_keeps_its_shape_and_leaves_room_for_the_actions() {
        let card = Bounds::new(point(px(100.), px(500.)), gpui::size(px(176.), px(261.)));
        let place = placement(card, 250., 1280., 800.);
        let shape = place.picture.size.width / place.picture.size.height;
        assert!((shape - 176. / 261.).abs() < 1e-3);
        assert_eq!(place.picture.size.height, px(352.));
        assert!(f32::from(place.picture.bottom()) + 250. <= 800.);
        assert_eq!(place.menu, 280.);
        // A wide card in a narrow window is limited by the width.
        let wide = Bounds::new(point(px(0.), px(0.)), gpui::size(px(320.), px(180.)));
        assert_eq!(placement(wide, 250., 400., 900.).picture.size.width, px(320.));
    }
    #[test]
    fn springs_start_and_end_where_they_should() {
        assert_eq!(settle(Duration::ZERO, 18.), 0.);
        assert!((settle(Duration::from_secs(1), 18.) - 1.).abs() < 1e-3);
        assert!(bounce(Duration::ZERO).abs() < 1e-6);
        assert!((bounce(Duration::from_secs(1)) - 1.).abs() < 1e-3);
        assert!(bounce(Duration::from_millis(260)) > 1.);
    }
}
