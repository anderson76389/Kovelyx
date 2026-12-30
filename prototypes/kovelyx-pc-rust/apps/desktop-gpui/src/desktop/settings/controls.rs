//! What the Settings pages are built of (`lib/settings/*`, `SettingsComponents.kt`): cards of rows that
//! open something, switch something or slide, and the dialogs that ask for a choice or a text.
use super::*;
use gpui::{
    AnyElement, Bounds, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, canvas, point, rgba, size, svg,
};
use std::{cell::Cell, collections::HashMap, rc::Rc};

pub(super) use dialog::words;
const TEXT: u32 = dialog::TEXT;
const MUTED: u32 = dialog::MUTED;
/// `--nuvio-border-subtle`, the edge and the dividers of a card, and `--nuvio-overlay-hover`.
const HAIRLINE: u32 = 0x252a2a8c;
const HOVER: u32 = 0xffffff14;
/// The track of a switch that is off: `borderDefault`, and on some pages `outlineVariant`.
pub(super) const BORDER: u32 = 0x252a2a;
pub(super) const OUTLINE: u32 = 0x49454f;
const RADIUS: f32 = 24.;
const SWITCH: Duration = Duration::from_millis(150);

pub(super) type Act = Rc<dyn Fn(&mut Player, &mut Context<Player>)>;
type Flip = Rc<dyn Fn(bool, &mut Player, &mut Context<Player>)>;
type Slide = Rc<dyn Fn(f32, &mut Player, &mut Context<Player>)>;
type Said = Rc<dyn Fn(f32, &gpui::App) -> String>;
type Show<T> = Rc<dyn Fn(&Desktop, &Context<Player>) -> T>;
/// Something that is found out while a frame is drawn, by the control it is about.
type Kept<T> = std::cell::RefCell<HashMap<SharedString, Rc<Cell<Option<T>>>>>;

/// What the controls of the open page remember between frames.
#[derive(Default)]
pub(in crate::desktop) struct Ui {
    /// The slider that is held or was just moved by a key, and its value.
    held: Option<(SharedString, f32)>,
    tracks: Kept<Bounds<Pixels>>,
    thumbs: Kept<motion::Glide>,
    /// The open dialogs, each over the one before it.
    asks: Vec<Ask>,
    /// The secret that is being typed is shown.
    pub(in crate::desktop) reveal: bool,
}
struct Ask {
    show: Show<Dialog>,
    /// What Enter does in its text field.
    submit: Option<Act>,
    /// What follows once it is gone, however it was closed.
    closed: Option<Act>,
    focus: FocusHandle,
}
impl Ui {
    pub(in crate::desktop) fn modal(&self) -> bool {
        !self.asks.is_empty()
    }
}

/// A text in the interface's language.
pub(super) fn say(cx: &gpui::App, key: &str) -> &'static str {
    let text = crate::locale::resource(cx, key, "");
    debug_assert!(!text.is_empty(), "{key} is not in locales.keys");
    text
}
/// The same with what is missing in it.
pub(super) fn fill(cx: &gpui::App, key: &str, args: &[crate::locale_format::Arg]) -> String {
    let text = crate::locale_format::text(cx, key, say(cx, key), args);
    debug_assert!(!text.contains("%1$"), "{key} is filled with something else");
    text
}

enum Icon {
    Glyph(&'static str),
    Logo(&'static str),
}

enum Kind {
    Open(Act),
    Switch { on: bool, run: Flip },
    Slider(Slider),
    /// Only says something.
    Note,
}
/// One row of a card.
pub(super) struct Row {
    id: SharedString,
    title: SharedString,
    about: Option<SharedString>,
    value: Option<SharedString>,
    icon: Option<Icon>,
    enabled: bool,
    kind: Kind,
}

pub(super) struct Slider {
    pub(super) value: f32,
    pub(super) range: std::ops::RangeInclusive<f32>,
    pub(super) step: f32,
    pub(super) shown: Said,
    /// Runs at every step on the way, and not only once the slider is let go.
    pub(super) live: bool,
    pub(super) run: Slide,
    pub(super) look: Look,
}
/// The release has four rows with a slider.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Look {
    /// Playback: the text under the title, and nothing between them.
    Plain,
    /// The same with the value beside both.
    Beside,
    /// `SettingsSliderRow`.
    Titled,
    /// `HoverPreviewDelayRow`, with Material's own slider.
    Material,
}
impl Slider {
    pub(super) fn new(
        value: f32,
        range: std::ops::RangeInclusive<f32>,
        step: f32,
        shown: impl Fn(f32, &gpui::App) -> String + 'static,
        run: impl Fn(f32, &mut Player, &mut Context<Player>) + 'static,
    ) -> Self {
        Self {
            value,
            range,
            step,
            shown: Rc::new(shown),
            live: false,
            run: Rc::new(run),
            look: Look::Plain,
        }
    }
    pub(super) fn looks(mut self, look: Look) -> Self {
        self.look = look;
        self
    }
    fn part(&self, value: f32) -> f32 {
        let (from, to) = (*self.range.start(), *self.range.end());
        ((value - from) / (to - from).max(f32::EPSILON)).clamp(0., 1.)
    }
    /// Where it is: under the pointer while it is held.
    fn now(&self, id: &SharedString, a: &Desktop) -> f32 {
        let held = a.native_settings.controls.held.as_ref();
        held.filter(|(held, _)| held == id)
            .map_or(self.value, |(_, value)| *value)
    }
    /// How many presses of a key it takes from one end to the other.
    fn steps(&self) -> f32 {
        ((self.range.end() - self.range.start()) / self.step).clamp(1., 100.)
    }
}
fn snapped(range: &std::ops::RangeInclusive<f32>, step: f32, part: f32) -> f32 {
    let (from, to) = (*range.start(), *range.end());
    let raw = from + (to - from) * part.clamp(0., 1.);
    (from + ((raw - from) / step).round() * step).clamp(from, to)
}

impl Row {
    fn new(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        about: impl Into<SharedString>,
        kind: Kind,
    ) -> Self {
        let about = about.into();
        Self {
            id: id.into(),
            title: title.into(),
            about: (!about.is_empty()).then_some(about),
            value: None,
            icon: None,
            enabled: true,
            kind,
        }
    }
    /// `SettingsRow`.
    pub(super) fn open(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        about: impl Into<SharedString>,
        run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
    ) -> Self {
        Self::new(id, title, about, Kind::Open(Rc::new(run)))
    }
    /// `SettingsSwitchRow`.
    pub(super) fn switch(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        about: impl Into<SharedString>,
        on: bool,
        run: impl Fn(bool, &mut Player, &mut Context<Player>) + 'static,
    ) -> Self {
        let run = Rc::new(run);
        Self::new(id, title, about, Kind::Switch { on, run })
    }
    /// `SettingsSliderRow`.
    pub(super) fn slider(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        about: impl Into<SharedString>,
        slider: Slider,
    ) -> Self {
        Self::new(id, title, about, Kind::Slider(slider))
    }
    /// `DebridInfoRow`: a line that says something about the rows.
    pub(super) fn note(id: &'static str, text: impl Into<SharedString>) -> Self {
        Self::new(id, text, "", Kind::Note)
    }
    /// What is chosen, at the end of the row.
    pub(super) fn value(mut self, value: impl Into<SharedString>) -> Self {
        self.value = Some(value.into()).filter(|value: &SharedString| !value.is_empty());
        self
    }
    pub(super) fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(Icon::Glyph(icon));
        self
    }
    /// The logo of a service, in its own colours.
    pub(super) fn logo(mut self, path: &'static str) -> Self {
        self.icon = Some(Icon::Logo(path));
        self
    }
    pub(super) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    /// Disabled by this too.
    pub(super) fn both(mut self, enabled: bool) -> Self {
        self.enabled &= enabled;
        self
    }
}

/// `NuvioSectionLabel`.
pub(super) fn label(text: impl Into<SharedString>) -> Div {
    words(12., 14.)
        .px(px(RADIUS))
        .text_color(rgb(MUTED))
        .font_weight(FontWeight::BOLD)
        .child(text.into())
}

/// A part of a page, under its label.
pub(super) fn titled(title: impl Into<SharedString>) -> Div {
    let title = title.into();
    let part = div().w_full().flex().flex_col().gap(px(12.));
    part.when(!title.is_empty(), |s| s.child(label(title)))
}
/// A card of rows under its label.
pub(super) fn section(
    title: impl Into<SharedString>,
    rows: Vec<Row>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    titled(title).child(card(rows, a, cx))
}

/// `SettingsGroup`.
pub(super) fn group(a: &Desktop) -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()))
}
pub(super) fn divider() -> Div {
    div().h(px(1.)).ml(px(78.)).bg(rgba(HAIRLINE))
}
/// A group of rows with a line between them.
pub(super) fn card(rows: Vec<Row>, a: &Desktop, cx: &Context<Player>) -> Div {
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate();
    group(a).children(rows.map(|(i, row)| {
        div()
            .when(i > 0, |s| s.child(divider()))
            .child(line(row, i == 0, i == last, a, cx))
    }))
}
/// The same without the lines.
pub(super) fn plain_card(rows: Vec<Row>, a: &Desktop, cx: &Context<Player>) -> Div {
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate();
    group(a).children(rows.map(|(i, row)| line(row, i == 0, i == last, a, cx)))
}

/// A row by itself, in a group with other things.
pub(super) fn line_of(row: Row, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    line(row, false, false, a, cx)
}
pub(super) fn line(row: Row, first: bool, last: bool, a: &Desktop, cx: &Context<Player>) -> AnyElement {
    if matches!(row.kind, Kind::Note) {
        return note(row.title).px(px(20.)).around(14.).into_any_element();
    }
    let rtl = crate::locale::is_rtl(cx);
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let ring = rgb(shell::colors(a).focus_ring.to_rgb_u32());
    // A switch fades by itself.
    let switches = matches!(row.kind, Kind::Switch { .. });
    let title = words(15., 22.)
        .text_color(rgb(TEXT))
        .font_weight(FontWeight::MEDIUM)
        .child(row.title.clone());
    let about = row
        .about
        .clone()
        .map(|about| words(14., 20.).opacity(0.92).text_color(rgb(MUTED)).child(about));
    let frame = div()
        .id(ElementId::Name(row.id.clone()))
        .aria_label(row.title.clone())
        .aria_description(row.about.clone().unwrap_or_default())
        .w_full()
        .border_2()
        .border_color(rgba(0))
        // The card does not cut its rows, so the outer ones follow its corners.
        .when(first, |s| s.rounded_t(px(RADIUS - 1.)))
        .when(last, |s| s.rounded_b(px(RADIUS - 1.)))
        .focus_visible(move |s| s.rounded(px(RADIUS - 1.)).border_color(ring));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let frame = {
        let (title, id) = (row.title.clone(), row.id.clone());
        let probe = canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                fixture::capture(&title, bounds);
                fixture::capture(&id, bounds);
            },
        );
        frame.relative().child(probe.absolute().inset_0())
    };
    if let Kind::Slider(slider) = row.kind {
        return slider_row(frame, row.id, title, about, slider, row.enabled, a, cx);
    }
    let icon = row.icon.map(|icon| {
        let glyph = match icon {
            Icon::Glyph(path) => svg()
                .path(path)
                .size(px(24.))
                .text_color(rgb(accent))
                .into_any_element(),
            Icon::Logo(path) => gpui::img(path).size(px(28.)).into_any_element(),
        };
        div()
            .flex_none()
            .size(px(42.))
            .rounded(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(accent << 8 | 31))
            .child(glyph)
    });
    let value = row.value.map(|value| {
        words(14., 20.)
            .flex_none()
            .max_w(gpui::relative(0.5))
            .truncate()
            .text_color(rgb(TEXT))
            .font_weight(FontWeight::MEDIUM)
            .child(value)
    });
    let texts = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(if switches { 4. } else { 2. }))
        .when(!row.enabled && switches, |s| s.opacity(0.52))
        .child(title)
        .children(about);
    let frame = frame
        .flex()
        .items_center()
        .gap(px(16.))
        .when(rtl, |s| s.flex_row_reverse().text_align(gpui::TextAlign::Right))
        .px(px(18.))
        .py(px(14.))
        .when(!row.enabled && !switches, |s| s.opacity(0.52))
        .children(icon)
        .child(texts)
        .children(value);
    let (frame, act): (_, Act) = match row.kind {
        Kind::Open(run) => (frame.role(Role::Button), run),
        Kind::Switch { on, run } => {
            let knob = switch(&row.id, on, row.enabled, BORDER, a, cx);
            let frame = frame
                .role(Role::Switch)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .child(knob);
            (frame, Rc::new(move |v, cx| run(!on, v, cx)))
        }
        Kind::Slider(_) | Kind::Note => unreachable!("drawn above"),
    };
    if !row.enabled {
        return frame.into_any_element();
    }
    let clicked = act.clone();
    frame
        .reach(cx)
        .cursor_pointer()
        .hover(|s| s.bg(rgba(HOVER)))
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if activate_key(event) {
                cx.stop_propagation();
                act(v, cx);
            }
        }))
        .into_any_element()
}

/// `SettingsSwitchVisual`: Material's switch. It is never shorter than 48 px, so its row is not either.
pub(super) fn switch(
    id: &SharedString,
    on: bool,
    enabled: bool,
    off: u32,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let colors = shell::colors(a);
    let mut thumbs = a.native_settings.controls.thumbs.borrow_mut();
    let slot = thumbs.entry(id.clone()).or_default().clone();
    let (at, moving) = motion::glide(&slot, if on { 1. } else { 0. }, SWITCH, motion::ease_out, cx);
    let size = 16. + 8. * at;
    let (track, thumb) = if at > 0.5 {
        (colors.secondary.to_rgb_u32(), colors.on_secondary.to_rgb_u32())
    } else {
        (off, MUTED)
    };
    // At 38 % as a whole: the track does not show through the thumb.
    let card = rgb(colors.background_elevated.to_rgb_u32());
    let seen = |color: u32| {
        let share = if enabled { 1. } else { 0.38 };
        card.blend(gpui::Rgba {
            a: share,
            ..rgb(color)
        })
    };
    div().flex_none().h(px(48.)).flex().items_center().child(
        div()
            .relative()
            .w(px(52.))
            .h(px(32.))
            .rounded_full()
            .bg(seen(track))
            .child(
                div()
                    .absolute()
                    .left(px(8. + 16. * at))
                    .top(px((32. - size) / 2.))
                    .size(px(size))
                    .rounded_full()
                    .bg(seen(thumb)),
            )
            .children(motion::next_frame(moving)),
    )
}

/// How the track of a slider is painted.
pub(super) enum Track {
    /// The part up to the thumb in the accent colour.
    Accent,
    /// Colours along the whole of it, and a light thumb.
    Colors(Vec<gpui::Rgba>),
    /// Material's `Slider`: a high track in two pieces with a dot at each step, and a thin handle.
    Material,
}

/// `NuvioSlider`: a track of 4 px and a thumb of 20 px.
pub(super) fn bar(
    id: SharedString,
    slider: &Slider,
    track: Track,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let thumb = if matches!(track, Track::Material) { 4. } else { 20. };
    let steps = slider.steps();
    let ui = &a.native_settings.controls;
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let part = slider.part(slider.now(&id, a));
    let dragging = ui.held.as_ref().is_some_and(|(held, _)| *held == id);
    let place_of = ui.tracks.borrow_mut().entry(id.clone()).or_default().clone();
    let measured = place_of.clone();
    let (moved, dropped) = (cx.weak_entity(), cx.weak_entity());
    let (move_id, drop_id) = (id.clone(), id.clone());
    let (range, step, run) = (slider.range.clone(), slider.step, slider.run.clone());
    let along = slider.live.then(|| slider.run.clone());
    let place = move |bounds: Bounds<Pixels>, x: Pixels| {
        let width = f32::from(bounds.size.width) - thumb;
        (f32::from(x - bounds.left()) - thumb / 2.) / width.max(1.)
    };
    let live = range.clone();
    let bar = canvas(
        move |bounds, _, _| measured.set(Some(bounds)),
        move |bounds, (), window, _| {
            if dragging {
                // The pointer may leave the slider while it holds it.
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() && event.pressed_button == Some(MouseButton::Left) {
                        let next = snapped(&live, step, place(bounds, event.position.x));
                        let _ = moved.update(cx, |v, cx| {
                            let held = &mut v.app().native_settings.controls.held;
                            if held
                                .replace((move_id.clone(), next))
                                .is_none_or(|(_, last)| last != next)
                            {
                                if let Some(run) = &along {
                                    run(next, v, cx);
                                }
                                cx.notify();
                            }
                        });
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && event.button == MouseButton::Left {
                        let _ = dropped.update(cx, |v, cx| {
                            let held = v.app().native_settings.controls.held.take();
                            if let Some((id, value)) = held
                                && id == drop_id
                            {
                                run(value, v, cx);
                            }
                            cx.notify();
                        });
                    }
                });
            }
            let middle = bounds.center().y;
            let width = f32::from(bounds.size.width) - thumb;
            let piece = |from: f32, to: f32| {
                let origin = point(bounds.left() + px(thumb / 2. + from), middle - px(2.));
                Bounds::new(origin, size(px(to - from), px(4.)))
            };
            let color = match track {
                Track::Material => {
                    let color =
                        |on: gpui::Rgba, off: u32| if enabled { on } else { rgba(0xf5f7f8 << 8 | off) };
                    let (strong, quiet) = (color(accent, 0x61), color(rgb(0x4a4458), 0x1f));
                    let handle = if dragging { 2. } else { 4. };
                    let at = width * part;
                    let (before, after) = (at - handle / 2. - 6., at + handle / 2. + 6.);
                    let high = |from: f32, to: f32, height: f32| {
                        let origin = point(bounds.left() + px(thumb / 2. + from), middle - px(height / 2.));
                        Bounds::new(origin, size(px(to - from), px(height)))
                    };
                    let round = |left: f32, right: f32| gpui::Corners {
                        top_left: px(left),
                        bottom_left: px(left),
                        top_right: px(right),
                        bottom_right: px(right),
                    };
                    if before > 0. {
                        let active = gpui::fill(high(0., before, 16.), strong);
                        window.paint_quad(active.corner_radii(round(8., 2.)));
                    }
                    if after < width {
                        let rest = gpui::fill(high(after, width, 16.), quiet);
                        window.paint_quad(rest.corner_radii(round(2., 8.)));
                    }
                    let last = steps.round() as usize;
                    for step in 0..=last {
                        let share = step as f32 / last.max(1) as f32;
                        let x = if step == last { width - 8. } else { share * width };
                        if step == last || x <= before || x >= after {
                            let dot = if share <= part { quiet } else { strong };
                            let dot = gpui::fill(high(x - 2., x + 2., 4.), dot);
                            window.paint_quad(dot.corner_radii(px(2.)));
                        }
                    }
                    let handle = gpui::fill(high(at - handle / 2., at + handle / 2., 44.), strong);
                    window.paint_quad(handle.corner_radii(px(2.)));
                    return;
                }
                Track::Accent => {
                    let base = if enabled { 0xf5f7f82e } else { 0xf5f7f814 };
                    window.paint_quad(gpui::fill(piece(0., width), rgba(base)).corner_radii(px(2.)));
                    let (active, thumb) = if enabled {
                        (accent, accent)
                    } else {
                        (rgba(MUTED << 8 | 97), rgb(MUTED))
                    };
                    window.paint_quad(gpui::fill(piece(0., width * part), active).corner_radii(px(2.)));
                    thumb
                }
                Track::Colors(colors) => {
                    let each = width / colors.len().saturating_sub(1).max(1) as f32;
                    for (i, pair) in colors.windows(2).enumerate() {
                        let shade = gpui::linear_gradient(
                            90.,
                            gpui::linear_color_stop(pair[0], 0.),
                            gpui::linear_color_stop(pair[1], 1.),
                        );
                        let from = each * i as f32;
                        window.paint_quad(gpui::fill(piece(from, from + each), shade));
                    }
                    rgb(TEXT)
                }
            };
            let origin = point(bounds.left() + px(width * part), middle - px(thumb / 2.));
            let round = gpui::fill(Bounds::new(origin, size(px(thumb), px(thumb))), color);
            window.paint_quad(round.corner_radii(px(thumb / 2.)));
        },
    );
    let press =
        move |v: &mut Player, event: &gpui::MouseDownEvent, _: &mut Window, cx: &mut Context<Player>| {
            if let Some(bounds) = place_of.get() {
                let value = snapped(&range, step, place(bounds, event.position.x));
                v.app().native_settings.controls.held = Some((id.clone(), value));
                cx.stop_propagation();
                cx.notify();
            }
        };
    div()
        .relative()
        .w_full()
        .h(px(48.))
        .child(bar.absolute().inset_0().size_full())
        .when(enabled, |bar| {
            bar.cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(press))
        })
}
/// The arrow keys of a slider.
pub(super) fn slides(
    frame: Stateful<Div>,
    id: &SharedString,
    slider: &Slider,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let value = slider.now(id, a);
    let (range, step, run) = (slider.range.clone(), slider.step, slider.run.clone());
    let steps = slider.steps();
    frame
        .role(Role::Slider)
        .aria_description((slider.shown)(value, cx))
        .reach(cx)
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            let by = match event.keystroke.key.as_str() {
                "right" => 1.,
                "left" => -1.,
                _ => return,
            };
            let part = (value - range.start()) / (range.end() - range.start()).max(f32::EPSILON);
            let next = snapped(&range, step, part + by / steps);
            if next != value {
                v.app().native_settings.controls.held = None;
                run(next, v, cx);
            }
            cx.stop_propagation();
        }))
}

/// The bar under its title and value.
#[allow(clippy::too_many_arguments)]
fn slider_row(
    frame: Stateful<Div>,
    id: SharedString,
    title: Div,
    about: Option<Div>,
    slider: Slider,
    enabled: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> AnyElement {
    let shown = (slider.shown)(slider.now(&id, a), cx);
    let look = slider.look;
    let (above, gap, track) = match look {
        Look::Plain | Look::Beside => (8., 0., Track::Accent),
        Look::Titled => (8., 8., Track::Accent),
        Look::Material => (12., 8., Track::Material),
    };
    let title = match look {
        Look::Plain | Look::Beside => title.font_weight(FontWeight::NORMAL),
        Look::Titled => title.lines(16. * dialog::SCALE, 24. * dialog::SCALE),
        Look::Material => title,
    };
    let (beside, about) = match look {
        Look::Beside => (about, None),
        _ => (None, about),
    };
    let head = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(div().flex_1().min_w_0().child(title).children(beside))
        .child(
            words(14., 20.)
                .flex_none()
                .text_color(rgb(shell::colors(a).secondary.to_rgb_u32()))
                .font_weight(FontWeight::SEMIBOLD)
                .child(shown),
        );
    let frame = frame
        .px(px(18.))
        .py(px(above))
        .flex()
        .flex_col()
        .gap(px(gap))
        .child(head)
        .children(about)
        .child(bar(id.clone(), &slider, track, enabled, a, cx));
    if !enabled {
        return frame.role(Role::Slider).opacity(0.55).into_any_element();
    }
    slides(frame, &id, &slider, a, cx).into_any_element()
}

/// One of the answers of a dialog (`DialogOption`).
pub(in crate::desktop) struct Pick {
    pub(super) label: String,
    pub(super) about: String,
    pub(super) leading: Option<AnyElement>,
    /// Next to it, outside of what is chosen.
    pub(super) trailing: Option<AnyElement>,
    pub(super) chosen: bool,
    pub(super) run: Act,
}
impl Pick {
    pub(super) fn new(
        label: impl Into<String>,
        chosen: bool,
        run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            about: String::new(),
            leading: None,
            trailing: None,
            chosen,
            run: Rc::new(run),
        }
    }
    pub(super) fn about(mut self, about: impl Into<String>) -> Self {
        self.about = about.into();
        self
    }
}

/// A dialog of a Settings page. It is made again for every frame, so it follows what it changes.
#[derive(Default)]
pub(in crate::desktop) struct Dialog {
    pub(in crate::desktop) title: String,
    pub(in crate::desktop) message: String,
    pub(in crate::desktop) error: String,
    pub(in crate::desktop) picks: Vec<Pick>,
    /// Several of them can be chosen.
    pub(in crate::desktop) many: bool,
    /// It stays open once something is chosen.
    pub(in crate::desktop) stays: bool,
    pub(in crate::desktop) extra: Option<AnyElement>,
    /// Small lines under what can be chosen.
    pub(in crate::desktop) foot: Vec<Div>,
    /// Without buttons there is one that closes the dialog.
    pub(in crate::desktop) buttons: Vec<dialog::Button>,
    /// There is no button at all.
    pub(in crate::desktop) bare: bool,
    /// On a sheet at the bottom edge of the window instead.
    pub(in crate::desktop) sheet: bool,
    /// A sheet of many rows: lower ones, without lines between them.
    pub(in crate::desktop) dense: bool,
    /// Stays under what scrolls on a sheet.
    pub(in crate::desktop) pinned: Option<AnyElement>,
}

/// A list of which one is chosen (`LanguageSelectionDialog`).
pub(super) fn one_of(title: &str, picks: Vec<Pick>) -> Dialog {
    Dialog {
        title: title.into(),
        picks,
        ..Default::default()
    }
}

impl Player {
    pub(in crate::desktop) fn ask_setting(
        &mut self,
        show: impl Fn(&Desktop, &Context<Player>) -> Dialog + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_setting_dialog(Rc::new(show), None, None, cx);
    }
    /// A dialog of several steps with fields of its own: what Enter does in them, and what follows
    /// once it is closed.
    pub(super) fn ask_sheet(
        &mut self,
        show: impl Fn(&Desktop, &Context<Player>) -> Dialog + 'static,
        submit: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        closed: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_setting_dialog(Rc::new(show), None, Some(Rc::new(closed)), cx);
        if let Some(ask) = self.app().native_settings.controls.asks.last_mut() {
            ask.submit = Some(Rc::new(submit));
        }
    }
    /// The same with what follows once it is closed.
    pub(super) fn ask_until(
        &mut self,
        show: impl Fn(&Desktop, &Context<Player>) -> Dialog + 'static,
        closed: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.open_setting_dialog(Rc::new(show), None, Some(Rc::new(closed)), cx);
    }
    fn open_setting_dialog(
        &mut self,
        show: Show<Dialog>,
        submit: Option<Act>,
        closed: Option<Act>,
        cx: &mut Context<Self>,
    ) {
        let (focus, window) = (cx.focus_handle(), self.main_window);
        let typing = submit.is_some();
        self.app().native_settings.controls.asks.push(Ask {
            show,
            submit,
            closed,
            focus: focus.clone(),
        });
        // The text field takes the focus by itself.
        if !typing {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
            });
        }
        cx.notify();
    }

    /// A dialog with the text field of the settings in it, and what Enter does there.
    pub(in crate::desktop) fn ask_with_text(
        &mut self,
        show: impl Fn(&Desktop, &Context<Player>) -> Dialog + 'static,
        submit: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.ask_in(Field::SettingText, String::new(), show, submit, cx);
    }
    /// A dialog with `field` in it, which has `text` in it already.
    pub(super) fn ask_in(
        &mut self,
        field: Field,
        text: String,
        show: impl Fn(&Desktop, &Context<Player>) -> Dialog + 'static,
        submit: impl Fn(&mut Player, &mut Context<Player>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        a.native_settings.controls.reveal = false;
        a.native_settings.text_error.clear();
        *a.fields.get_mut(field) = text;
        self.open_setting_dialog(Rc::new(show), Some(Rc::new(submit)), None, cx);
        self.app().fields.focus_on(field);
    }

    /// Asks for a text. `save` gets it, without the spaces around it, and closes the dialog.
    pub(super) fn ask_text(
        &mut self,
        question: TextQuestion,
        save: impl Fn(String, &mut Player, &mut Context<Player>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let TextQuestion {
            title,
            text,
            secret,
            clears,
            above,
        } = question;
        let field = if secret {
            Field::SettingSecret
        } else {
            Field::SettingText
        };
        let a = self.app();
        a.native_settings.controls.reveal = false;
        a.native_settings.text_error = String::new();
        *a.fields.get_mut(field) = text;
        let submit: Act = Rc::new(move |v: &mut Player, cx: &mut Context<Player>| {
            let a = v.app();
            if !a.native_settings.asking {
                let text = a.fields.get(field).trim().to_owned();
                save(text, v, cx);
            }
        });
        let press = submit.clone();
        let show = move |a: &Desktop, cx: &Context<Player>| {
            let (press, idle) = (press.clone(), !a.native_settings.asking);
            let mut buttons = vec![
                dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                    v.close_setting_dialog(window, cx);
                })
                .enabled(idle),
            ];
            if clears {
                buttons.push(dialog::Button::plain(say(cx, "action_clear"), move |v, _, cx| {
                    let a = v.app();
                    a.native_settings.text_error.clear();
                    a.fields.get_mut(field).clear();
                    a.fields.focus_on(field);
                    cx.notify();
                }));
            }
            let save = dialog::Button::accent(say(cx, "action_save"), move |v, _, cx| press(v, cx));
            buttons.push(save.busy(!idle));
            let extra = div().w_full().flex().flex_col().gap(px(12.));
            Dialog {
                title: title.into(),
                error: a.native_settings.text_error.clone(),
                extra: Some(
                    extra
                        .child(above(a, cx))
                        .child(text_input(field, title, a, cx))
                        .into_any_element(),
                ),
                buttons,
                ..Default::default()
            }
        };
        self.open_setting_dialog(Rc::new(show), Some(submit), None, cx);
        self.app().fields.focus_on(field);
    }
    /// A new text has not been found wrong yet.
    pub(in crate::desktop) fn setting_text_edited(&mut self) {
        self.app().native_settings.text_error.clear();
    }
    /// Enter in the text field of a dialog.
    pub(in crate::desktop) fn submit_setting(&mut self, cx: &mut Context<Self>) {
        let ask = self.app().native_settings.controls.asks.last();
        if let Some(submit) = ask.and_then(|ask| ask.submit.clone()) {
            submit(self, cx);
        }
    }

    pub(in crate::desktop) fn close_setting_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ui = &self.app().native_settings;
        // What is being checked is saved, or said to be wrong, first.
        if ui.asking && ui.controls.modal() {
            return true;
        }
        if usenet::holds(self, cx) {
            return true;
        }
        if !self.drop_setting_dialog(cx) {
            return false;
        }
        let under = self.app().native_settings.controls.asks.last();
        let under = under.map(|ask| ask.focus.clone());
        under.unwrap_or(self.focus.clone()).focus(window, cx);
        true
    }
    /// The same from where there is no window at hand.
    pub(in crate::desktop) fn drop_setting_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let a = self.app();
        let Some(closed) = a.native_settings.controls.asks.pop() else {
            return false;
        };
        if closed.submit.is_some() {
            a.fields.get_mut(Field::SettingText).clear();
        }
        if matches!(
            a.fields.focus,
            Some(Field::SettingText | Field::SettingSecret | Field::SettingArea | Field::Form(_))
        ) {
            a.fields.focus = None;
            a.fields.marked = None;
        }
        if let Some(then) = closed.closed {
            then(self, cx);
        }
        cx.notify();
        true
    }
}

/// What [`Player::ask_text`] asks.
pub(super) struct TextQuestion {
    pub(super) title: &'static str,
    pub(super) text: String,
    pub(super) secret: bool,
    pub(super) clears: bool,
    /// Shown above the field.
    pub(super) above: Show<AnyElement>,
}
/// A line of a dialog, smaller than its message.
pub(super) fn note(text: impl Into<SharedString>) -> Div {
    words(12., 16.).text_color(rgb(MUTED)).child(text.into())
}

/// `SettingsOutlinedTextField`: its label moves onto the outline once there is a text or the focus.
pub(super) fn text_input(field: Field, title: &str, a: &Desktop, cx: &Context<Player>) -> Div {
    outlined(field, "setting-text", title, "", a, cx)
}
/// The same with `hint` in it while it is empty, which keeps the label where it is.
pub(super) fn outlined(
    field: Field,
    id: &'static str,
    title: &str,
    hint: &str,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32() << 8 | 191;
    let active = a.fields.focus == Some(field);
    let floats = active || !hint.is_empty() || !a.fields.get(field).is_empty();
    // Without a title there is no way to show it either.
    let secret = matches!(
        field,
        Field::SettingSecret | Field::MetadataKey | Field::ServerPassword
    ) && !title.is_empty();
    let label = if floats { words(12., 16.) } else { words(15., 22.) };
    let label = label
        .absolute()
        .when(floats, |s| {
            s.top(px(-8.)).left(px(12.)).px(px(4.)).bg(dialog::surface(a))
        })
        .when(!floats, |s| s.top(px(17.)).left(px(16.)))
        .text_color(if active { rgba(accent) } else { rgb(MUTED) })
        .child(title.to_owned());
    let input = super::super::text_field::input(field, id, hint, a, cx)
        .max_w_full()
        .h(px(56.))
        .py(px(0.))
        .px(px(15.))
        .when(secret, |s| s.pr(px(51.)))
        .flex()
        .items_center()
        .rounded(px(4.))
        .border_color(if active { rgba(accent) } else { rgba(0x49454f6b) })
        .when(active, |s| s.border_2())
        .bg(dialog::surface(a))
        .text_size(px(15. * dialog::SCALE))
        .line_height(px(22. * dialog::SCALE))
        .aria_label(title.to_owned());
    let reveal = a.native_settings.controls.reveal;
    let eye = secret.then(|| {
        let (key, icon) = if reveal {
            ("settings_hide_secret", "material:visibilityOff")
        } else {
            ("settings_show_secret", "material:visibility")
        };
        icon_button(
            "setting-reveal".into(),
            say(cx, key),
            icon,
            rgb(MUTED),
            cx,
            |v, cx| {
                let reveal = &mut v.app().native_settings.controls.reveal;
                *reveal = !*reveal;
                cx.notify();
            },
        )
        .absolute()
        .top(px(4.))
        .right(px(4.))
    });
    let label = (!title.is_empty()).then_some(label);
    div()
        .relative()
        .w_full()
        .child(input)
        .children(label)
        .children(eye)
}

/// The outlined field over several lines.
pub(super) fn text_box(
    id: &'static str,
    label: &str,
    heights: (f32, f32),
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let active = a.fields.focus == Some(Field::SettingArea);
    let accent = shell::colors(a).secondary.to_rgb_u32() << 8 | 191;
    super::super::text_area::area(Field::SettingArea, id, label, heights, a, cx)
        .p(px(15.))
        .rounded(px(4.))
        .border_1()
        .border_color(if active { rgba(accent) } else { rgba(0x49454f6b) })
        .when(active, |s| s.border_2().p(px(14.)))
        .bg(dialog::surface(a))
        .text_color(rgb(TEXT))
        .text_size(px(16. * dialog::SCALE))
        .line_height(px(24. * dialog::SCALE))
}

/// An `IconButton`: 24 px in 48.
pub(super) fn icon_button(
    id: SharedString,
    label: impl Into<SharedString>,
    icon: &'static str,
    ink: gpui::Rgba,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    div()
        .id(ElementId::Name(id))
        .role(Role::Button)
        .aria_label(label.into())
        .flex_none()
        .size(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .reach(cx)
        .cursor_pointer()
        .hover(|s| s.bg(rgba(HOVER)))
        .focus_visible(|s| s.border_2().border_color(rgb(TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .child(svg().path(icon).size(px(24.)).text_color(ink))
}

/// A sheet of rows to choose one from (`NuvioBottomSheetActionRow`), or of something else.
fn sheet_content(
    title: SharedString,
    extra: Option<AnyElement>,
    picks: Vec<Pick>,
    dense: bool,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let row = |(i, pick): (usize, Pick)| {
        let run = pick.run;
        let label: SharedString = pick.label.into();
        let row = div()
            .id(("setting-pick", i))
            .role(Role::RadioButton)
            .aria_label(label.clone())
            .aria_selected(pick.chosen)
            .relative()
            .flex_none()
            .mx(px(8.))
            .min_h(px(if dense { 48. } else { 56. }))
            .p(px(6.))
            .flex()
            .items_center()
            .gap(px(14.))
            .rounded(px(12.))
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xf5f7f814)))
            .focus_visible(|s| s.border_color(rgb(TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.drop_setting_dialog(cx);
                run(v, cx);
            }))
            .when(dense && pick.chosen, |s| {
                s.text_color(rgb(accent)).font_weight(FontWeight::SEMIBOLD)
            })
            .children(pick.leading)
            .child(words(15., 22.).flex_1().min_w_0().truncate().child(label.clone()))
            .when(pick.chosen, |s| {
                let check = svg()
                    .path("material:check")
                    .size(px(if dense { 20. } else { 24. }));
                s.child(check.text_color(rgb(accent)))
            });
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let row = {
            let probe = canvas(
                |_, _, _| (),
                move |bounds, _, _, _| fixture::capture(&label, bounds),
            );
            row.child(probe.absolute().inset_0())
        };
        div()
            .flex_none()
            .when(i > 0 && !dense, |s| {
                s.child(div().mx(px(16.)).h(px(1.)).bg(rgba(0x252a2aff)))
            })
            .child(row)
    };
    let heading = words(18., 24.)
        .flex_none()
        .px(px(16.))
        .around(14.)
        .font_weight(FontWeight::SEMIBOLD)
        .child(title);
    let rows = !picks.is_empty();
    div()
        .id("setting-sheet-content")
        .w_full()
        .min_h_0()
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .flex()
        .flex_col()
        .when(rows, |s| s.pb(px(16.)).child(heading))
        .children(picks.into_iter().enumerate().map(row))
        .children(extra)
}

pub(in crate::desktop) fn overlay(a: &Desktop, window: &Window, cx: &Context<Player>) -> Vec<Stateful<Div>> {
    let asks = a.native_settings.controls.asks.iter().enumerate();
    let layer = |(i, ask)| {
        div()
            .id(("setting-ask", i))
            .absolute()
            .inset_0()
            .child(asked(ask, a, window, cx))
    };
    asks.map(layer).collect()
}
fn asked(ask: &Ask, a: &Desktop, window: &Window, cx: &Context<Player>) -> Stateful<Div> {
    let Dialog {
        title,
        message,
        error,
        picks,
        many,
        stays,
        extra,
        foot,
        mut buttons,
        bare,
        sheet,
        dense,
        pinned,
    } = (ask.show)(a, cx);
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_setting_dialog(window, cx);
    };
    if sheet {
        let content = sheet_content(title.clone().into(), extra, picks, dense, a, cx);
        let content = div()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(content.max_h(crate::title_bar::room(window).height * 0.8))
            .children(pinned);
        return dialog::sheet(
            "setting-sheet",
            title.into(),
            content,
            &ask.focus,
            close,
            a,
            window,
            cx,
        );
    }
    if buttons.is_empty() && !bare {
        buttons.push(dialog::Button::plain(say(cx, "action_done"), close));
    }
    let pick = |(i, pick): (usize, Pick)| {
        let choice = dialog::Choice {
            id: format!("setting-pick-{i}"),
            label: pick.label,
            about: pick.about,
            leading: pick.leading,
            chosen: pick.chosen,
            enabled: true,
            one_of_many: !many,
        };
        let run = pick.run;
        let run = move |v: &mut Player, cx: &mut Context<Player>| {
            if !many && !stays {
                v.drop_setting_dialog(cx);
            }
            run(v, cx);
        };
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let label = SharedString::from(choice.label.clone());
        let choice = dialog::choice(choice, run, a, cx);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let choice = {
            let probe = canvas(
                |_, _, _| (),
                move |bounds, _, _, _| fixture::capture(&label, bounds),
            );
            choice.relative().child(probe.absolute().inset_0())
        };
        match pick.trailing {
            None => choice.into_any_element(),
            Some(trailing) => div()
                .w_full()
                .flex_none()
                .flex()
                .items_center()
                .child(choice.flex_1().min_w_0())
                .child(trailing)
                .into_any_element(),
        }
    };
    let picks: Vec<_> = picks.into_iter().enumerate().map(pick).collect();
    let list = div()
        .id("setting-picks")
        .max_h(px(420.))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .flex()
        .flex_col()
        .gap(px(8.));
    let error = (!error.is_empty()).then(|| note(error).text_color(rgb(dialog::DANGER)));
    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(extra)
        .when(!picks.is_empty(), |s| s.child(list.children(picks)))
        .children(foot)
        .children(error);
    let panel = dialog::Panel {
        id: "setting-dialog",
        title: title.into(),
        text: (!message.is_empty()).then(|| message.into_any_element()),
        body: Some(body.into_any_element()),
        buttons,
    };
    dialog::panel(panel, &ask.focus, close, a, window, cx)
}

#[cfg(test)]
mod tests {
    use super::snapped;
    #[test]
    fn a_slider_stops_at_its_steps_and_ends() {
        assert_eq!(snapped(&(97.0..=100.), 0.5, 0.49), 98.5);
        assert_eq!(snapped(&(0.0..=3.5), 0.5, 1.4), 3.5);
        assert_eq!(snapped(&(5.0..=45.), 5., -1.), 5.);
        assert_eq!(snapped(&(1.0..=10.), 1., 0.5), 6.);
    }
}
