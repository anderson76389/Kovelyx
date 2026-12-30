//! The featured titles at the top of Home (`HomeHeroSection.kt`, `HomeView.svelte`): their pictures
//! fade into each other and move with the page, and all of a title's text is the way to its page.
use super::pager::{Layer, swipes, wrapped};
use super::*;
use crate::desktop::{
    art::Pan,
    backdrop::{BANNER_SIDE, blurred, lag, picture, side_shade, stripes, ultrawide},
    frame_clock,
    hero_fade::HeroSlot,
    hero_placeholder::{PlaceholderOptions, pending_kind, placeholder},
    motion, shell, spatial,
};
use crate::locale::tr;
use gpui::{AnyElement, Stateful, relative};
use nuvio_core::meta_screen::MetaScreenBackgroundMode as Mode;

/// How far a page's picture and text move while it turns, out of the width.
const PICTURE_SHIFT: f32 = 0.055;
const COPY_SHIFT: f32 = 0.18;
const INK: u32 = 0xf5f7f8;
const TEXT: f32 = 1.08;
/// The banner's height, and the room left of its text and below it.
pub(super) fn dimensions(width: f32, height: f32) -> (f32, f32, f32) {
    let u = ultrawide(width, height);
    let h = (width * 0.56).clamp(460., 640.);
    let p = padding(width);
    (
        (h + (height - h).max(0.) * u).round(),
        (p + (120. - p) * u).round(),
        (40. + 152. * u).round(),
    )
}

pub(in crate::desktop) fn banner_height(width: f32, height: f32) -> f32 {
    dimensions(width, height).0
}

fn mode(a: &Desktop) -> Mode {
    a.data.as_ref().map_or(Mode::Normal, |data| {
        background_mode(&data.poster.home_background_mode)
    })
}

pub(super) fn picture_of(item: &MetaPreview) -> Option<&String> {
    let url = item.banner.as_ref().or(item.poster.as_ref());
    url.filter(|url| !url.trim().is_empty())
}

/// A title's own color for the page.
fn swatch(a: &Desktop, page: f32) -> Option<u32> {
    let item = a.home.slides.get(wrapped(page, a.home.slides.len()))?;
    let url = picture_of(item)?;
    a.artwork.detail_swatch(url).or_else(|| {
        // Until its picture is there the page keeps the color it had.
        let waits = a.artwork.variant_outcome(url, 1920).is_none();
        a.home.swatch.get().filter(|_| waits)
    })
}

fn mixed(from: u32, to: u32, part: f32) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let (a, b) = (((from >> shift) & 255) as f32, ((to >> shift) & 255) as f32);
        color << 8 | (a + (b - a) * part).round() as u32
    })
}

/// The page behind the banner takes the color of the titles on screen.
pub(in crate::desktop) fn hero_background_color(a: &Desktop) -> u32 {
    let base = base_background(a);
    if mode(a) == Mode::Normal {
        return base;
    }
    let (at, _) = a.home.pager.position(frame_clock::now());
    let (page, part) = (at.floor(), at - at.floor());
    let first = swatch(a, page);
    if part == 0. {
        a.home.swatch.set(first);
        return crate::desktop::details::backdrop_tint(first, base);
    }
    let (first, second) = (first.unwrap_or(base), swatch(a, page + 1.).unwrap_or(base));
    crate::desktop::details::backdrop_tint(Some(mixed(first, second, part)), base)
}

/// The backdrop of the whole page, in the two modes that have one.
pub(in crate::desktop) fn persistent_background(a: &Desktop) -> Option<Div> {
    let mode = mode(a);
    let enabled = a.home.settings.hero_enabled && a.home.featured().is_some();
    if !enabled || mode != Mode::Cinematic {
        a.home.backdrop_url.take();
        return (enabled && mode == Mode::DominantColor)
            .then(|| div().absolute().inset_0().bg(rgb(hero_background_color(a))));
    }
    let (at, _) = a.home.pager.position(frame_clock::now());
    let slides = &a.home.slides;
    let picture = |page| picture_of(&slides[wrapped(page, slides.len())]);
    let current = picture(at.floor());
    let mut pictures = Vec::with_capacity(3);
    let mut last = a.home.backdrop_url.borrow_mut();
    // Keep requesting the current picture even when the previous one covers the wait.
    match current {
        Some(url) if a.artwork.has_cinematic_backdrop(url) => {
            if last.as_ref() != Some(url) {
                *last = Some(url.clone());
            }
        }
        Some(url) if a.artwork.variant_outcome(url, 1920).is_none() => {
            if let Some(previous) = last
                .as_ref()
                .filter(|prev| a.artwork.has_cinematic_backdrop(prev))
            {
                pictures.push((previous, 1.));
            }
        }
        _ => *last = None,
    }
    if let Some(url) = current {
        pictures.push((url, 1.));
    }
    let part = at - at.floor();
    if part > 0.
        && let Some(next) = picture(at.floor() + 1.)
    {
        pictures.push((next, part));
    }
    Some(blurred(a, base_background(a), &pictures))
}

/// Where the banner's parts are.
#[derive(Clone, Copy)]
struct Stage {
    /// The page's width, and how far the picture goes on to the left of it, under the sidebar.
    width: f32,
    rail: f32,
    /// The banner's height, and the picture's, which goes on behind the rows.
    height: f32,
    backdrop: f32,
    /// How far the page is pulled past its top, already part of the picture's height.
    stretch: f32,
    pad: f32,
    bottom: f32,
}

/// The pictures, the trailer over them, of which `trailer` shows, and their shades. `waiting` draws what stands in for a
/// picture that is on its way.
fn backdrop(
    a: &Desktop,
    layers: &[Layer],
    stage: Stage,
    waiting: impl Fn() -> PlaceholderOptions,
    trailer: f32,
    window: &Window,
) -> Div {
    let home = &a.home;
    let calm = 1. - ultrawide(stage.width, crate::title_bar::room(window).height.into());
    let offset = home.scrolled().min(stage.height);
    // The picture lags behind the page, grows a little and fades.
    let (behind, growth) = lag(offset, calm);
    let stretched = 1. + stage.stretch * calm / stage.backdrop.max(1.);
    let faded = if stage.backdrop > stage.height {
        (offset / stage.height).powi(2)
    } else {
        0.
    };
    let count = home.slides.len();
    let current = home.pager.index(count);
    let featured = home.featured();
    let cinematic = mode(a) == Mode::Cinematic && featured.and_then(picture_of).is_some();
    let color = hero_background_color(a);
    let shade = |alpha: f32| rgba(color << 8 | (alpha * 255.).round() as u32);
    let full = stage.width + stage.rail;
    let stripes = stripes(stage.backdrop, cinematic, window.scale_factor());
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let mut view = div()
        .absolute()
        .top_0()
        .left(px(-stage.rail))
        .w(px(full))
        .h(px(stage.backdrop))
        .overflow_hidden()
        .map(|view| {
            if cinematic {
                view.opacity(1. - faded)
            } else {
                view.bg(rgb(color))
            }
        });
    let preview = &home.trailer_preview;
    let plays = featured.is_some_and(|item| preview.plays_for(&item.stable_key()));
    if home.trailers {
        preview.fit(full, stage.backdrop, window.scale_factor(), true);
    }
    let still = layers.len() == 1;
    let arrived = featured
        .and_then(picture_of)
        .filter(|_| cache.is_some())
        .is_none_or(|url| a.artwork.variant_outcome(url, 1920).is_some());
    let waiting_for_art = still && !plays && !arrived;
    let covered = waiting_for_art
        && cinematic
        && home
            .backdrop_url
            .borrow()
            .as_ref()
            .is_some_and(|url| a.artwork.has_cinematic_backdrop(url));
    if let Some(kind) = pending_kind(true, true, false, waiting_for_art && !covered, false) {
        view = view.child(
            placeholder(kind, waiting())
                .absolute()
                .top_0()
                .left_0()
                .w_full()
                .h(px(stage.height)),
        );
    }
    if let Some(cache) = cache {
        for layer in layers {
            let Some(url) = home.slides.get(layer.index).and_then(picture_of) else {
                continue;
            };
            let pan = Pan {
                x: -layer.offset * stage.width * PICTURE_SHIFT,
                y: behind,
                zoom: growth * stretched,
                from_top: stage.stretch > 0.01,
            };
            view = view.children(picture(
                stage.backdrop,
                cinematic,
                window.scale_factor(),
                layer.alpha,
                |piece| a.artwork.banner(cache.clone(), url.clone(), pan, piece),
            ));
        }
        if still && arrived && count > 1 {
            // The titles next to it have to be there when the banner turns.
            for index in [(current + 1) % count, (current + count - 1) % count] {
                let slide = &home.slides[index];
                if let Some(url) = picture_of(slide) {
                    view = view.child(a.artwork.prepare(cache.clone(), url.clone(), 1920));
                }
                if let Some(url) = slide.logo.as_ref().filter(|url| !url.trim().is_empty()) {
                    view = view.child(a.artwork.prepare_logo(cache.clone(), url.clone(), 704));
                }
            }
        }
    }
    if plays {
        view = view.children(picture(
            stage.backdrop,
            cinematic,
            window.scale_factor(),
            trailer,
            |piece| preview.piece(piece).expect("a trailer that plays has a frame"),
        ));
    }
    let top = linear_gradient(
        180.,
        linear_color_stop(shade(0.82), 0.),
        linear_color_stop(shade(0.), 1.),
    );
    let edge = || div().absolute().left_0().right_0();
    view.child(edge().top_0().h(px(160.)).bg(top))
        .child(side_shade(stripes, full, color, &BANNER_SIDE, 1.))
        .when(!cinematic, |view| {
            // GPUI rounds the clip outwards and the gradient to the nearest pixel.
            // Cover the extra row while keeping the original 300 px fade.
            const FADE: f32 = 300.;
            const OVERDRAW: f32 = 1.;
            let height = FADE + OVERDRAW;
            let bottom = linear_gradient(
                180.,
                linear_color_stop(shade(0.), 0.),
                linear_color_stop(shade(1.), FADE / height),
            );
            view.child(edge().bottom(px(-OVERDRAW)).h(px(height)).bg(bottom))
                .when(faded > 0., |view| {
                    view.child(div().absolute().inset_0().bg(shade(faded)))
                })
        })
}

/// A title's logo, or its name when it has none.
fn title(a: &Desktop, item: &MetaPreview) -> Div {
    let name = || {
        div()
            .w_full()
            .lines(48. * TEXT, 52. * TEXT)
            .font_weight(FontWeight::EXTRA_BOLD)
            .line_clamp(3)
            .text_ellipsis()
            .child(item.name.clone())
    };
    let cache = a.data.as_ref().and_then(|d| d.images.as_ref());
    let logo = item.logo.as_ref().filter(|url| !url.trim().is_empty());
    let Some((cache, url)) = cache.zip(logo) else {
        return name();
    };
    // The name is for a title whose logo cannot be shown. While one is on its way its place is empty.
    if a.artwork.variant_outcome(url, 704) == Some(false) {
        return name();
    }
    let logo = a.artwork.logo(cache.clone(), url.clone(), 704);
    div()
        .relative()
        .w_full()
        .h(px(120.))
        .child(logo.absolute().top_0().left_0().w(relative(0.74)).h_full())
}

/// What the title is called and says about itself, and the way to its page.
fn copy(a: &Desktop, layer: Layer, stage: Stage, cx: &Context<Player>) -> Option<Div> {
    let home = &a.home;
    let item = home.slides.get(layer.index)?;
    let current = layer.index == home.pager.index(home.slides.len());
    let key = "home_hero_view_details";
    let details = tr(cx, "home_view_details", "View Details");
    let pill = div()
        .relative()
        .h(px(48.))
        .px(px(24.))
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(40.))
        .bg(rgb(INK))
        .text_color(rgb(hero_background_color(a)))
        .text_size(px(14. * TEXT))
        .line_height(px(20. * TEXT))
        .font_weight(FontWeight::BOLD)
        .child(details)
        .when(current, |pill| {
            let ring = shell::colors(a).focus_ring.to_rgb_u32();
            pill.child(a.spatial.ring(key.into(), 40., ring))
        });
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let pill = pill.child(
        gpui::canvas(|_, _, _| (), |b, _, _, _| HOME_HERO_DETAILS_BOUNDS.set(Some(b)))
            .absolute()
            .inset_0(),
    );
    let actions = row().pt(px(24.)).gap(px(12.)).child(pill);
    let description = item.description.as_ref().filter(|text| !text.trim().is_empty());
    let text = col()
        .w_full()
        .items_start()
        .gap_0()
        .text_color(rgb(INK))
        .child(title(a, item))
        .child(super::hero_meta::lines(a, item, INK, cx).pt(px(12.)))
        .children(description.map(|text| {
            div()
                .w_full()
                .lines(16. * TEXT, 22. * TEXT)
                .down(16.)
                .line_clamp(4)
                .text_ellipsis()
                .child(text.clone())
        }))
        .child(actions);
    let block: AnyElement = if current {
        let (kind, id) = (item.kind.clone(), item.id.clone());
        let open = move |v: &mut Player, cx: &mut Context<Player>| {
            v.open_details(kind.clone(), id.clone(), cx);
        };
        let clicked = open.clone();
        let block: Stateful<Div> = div()
            .id("hero-details")
            .role(Role::Button)
            .aria_label(format!("{}, {details}", item.name))
            .w_full()
            .cursor_pointer()
            .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
            .child(text);
        spatial::bare_target(block, key.into(), a, cx, open).into_any_element()
    } else {
        text.into_any_element()
    };
    Some(
        div()
            .absolute()
            .left(px(stage.pad - layer.offset * stage.width * COPY_SHIFT))
            .bottom(px(stage.bottom))
            .w(px((stage.width - stage.pad - 32.).max(100.) * 0.58))
            .opacity(layer.alpha)
            .child(block),
    )
}

/// `HeroPageIndicatorRow`.
fn dots(a: &Desktop, layers: &[Layer], pad: f32, cx: &Context<Player>) -> Option<Div> {
    let count = a.home.slides.len();
    let dot = |n: usize| {
        let shown = layers
            .iter()
            .filter(|layer| layer.index == n)
            .fold(0_f32, |most, layer| most.max(layer.alpha));
        div()
            .id(("hero-page", n))
            .role(Role::Button)
            .aria_label(format!("Show featured title {}", n + 1))
            .cursor_pointer()
            .flex_none()
            .w(px(8. + 24. * shown))
            .h(px(8.))
            .rounded_full()
            .bg(rgb(INK))
            .opacity(0.35 + 0.57 * shown)
            .on_click(cx.listener(move |v, _, _, cx| v.feature(n, cx)))
    };
    let row = row().absolute().right(px(pad)).bottom(px(40.)).gap(px(8.));
    (count > 1).then(|| row.children((0..count).map(dot)))
}

pub(in crate::desktop) fn round_button(
    id: &'static str,
    label: &'static str,
    icon: &'static str,
    a: &Desktop,
) -> Stateful<Div> {
    let card = shell::colors(a).background_card.to_rgb_u32();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .absolute()
        .top(px(32.))
        .size(px(48.))
        .rounded_full()
        .bg(rgba(card << 8 | 209))
        .flex()
        .items_center()
        .justify_center()
        .child(gpui::svg().path(icon).size(px(24.)).text_color(rgb(INK)))
}

pub(in crate::desktop) fn shows_hero_slot(a: &Desktop) -> bool {
    let home = &a.home;
    a.data.is_some()
        && home.settings.hero_enabled
        && (!home.slides.is_empty()
            || home.is_loading()
            || !a.rails.is_empty()
            || a.home_collections.iter().any(|c| !c.folders.is_empty()))
}

/// `rail` is how far the artwork goes on to the left of the page, under the sidebar.
pub(in crate::desktop) fn hero(
    a: &Desktop,
    width: f32,
    rail: f32,
    height: f32,
    window: &Window,
    cx: &Context<Player>,
) -> Option<Div> {
    let home = &a.home;
    let active = window.is_window_active() && window.is_visible();
    home.in_front.set(active);
    let clock = cx.background_executor().now();
    let slot = if !shows_hero_slot(a) {
        HeroSlot::NoSlot
    } else if home.slides.is_empty() && home.is_loading() {
        HeroSlot::MetadataPending
    } else {
        HeroSlot::Content
    };
    home.metadata_fade
        .borrow_mut()
        .update(0, slot, active && !cx.reduce_motion(), clock);
    if slot == HeroSlot::NoSlot {
        home.placeholder_since.set(None);
        return None;
    }
    let (h, pad, bottom) = dimensions(width, height);
    home.tall.set(h);
    let options = || {
        let started = home.placeholder_since.get().unwrap_or(clock);
        home.placeholder_since.set(Some(started));
        PlaceholderOptions {
            background: base_background(a),
            // The placeholder begins where the rows do, also in a very wide window.
            section_padding: padding(width),
            bottom_padding: bottom,
            active,
            started,
        }
    };
    // The overlay paints only the decorative skeleton. The actual controls below are
    // created once and remain responsive during the release's 320ms exit transition.
    let metadata_overlay = home.metadata_fade.borrow().overlay(options, clock);
    let slot = div().w_full().relative().flex_none();
    if home.slides.is_empty() {
        if metadata_overlay.is_none() {
            home.placeholder_since.set(None);
        }
        // Settled Home with real rows reserves the slot after the skeleton exits.
        return Some(slot.h(px(h)).children(metadata_overlay));
    }
    let now = frame_clock::now();
    let at = f32::from(home.scroll.offset().y);
    if home.moved.get().0 != at {
        home.moved.set((at, Some(now)));
    }
    let (stretch, springs) = home.stretch.now();
    let (layers, moving) = home.pager.layers(home.slides.len(), now);
    let stage = Stage {
        width,
        rail,
        height: h,
        backdrop: h.max(height.round()) + stretch,
        stretch,
        pad,
        bottom,
    };
    let (trailer, fading) = home.trailer_preview.share(cx);
    let sound = trailer::sound_button(a, pad, trailer, cx);
    let (label, icon) = if window.is_fullscreen() {
        (
            tr(cx, "action_exit_fullscreen", "Exit fullscreen"),
            "icon-fullscreen-exit",
        )
    } else {
        (tr(cx, "action_fullscreen", "Fullscreen"), "icon-fullscreen")
    };
    let fullscreen = round_button("home-fullscreen", label, icon, a)
        .reach_in(spatial::Place::Aside, cx)
        .right(px(pad))
        .on_click(|_, window, _| window.toggle_fullscreen());
    let content = div()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h(px(h + stretch))
        .overflow_hidden()
        .children((home.slides.len() > 1).then(|| swipes(a, width, cx)))
        .children(layers.iter().filter_map(|layer| copy(a, *layer, stage, cx)))
        .children(sound)
        .child(fullscreen)
        .children(dots(a, &layers, pad, cx));
    Some(
        slot.h(px(h + stretch))
            .child(backdrop(a, &layers, stage, options, trailer, window))
            .child(content)
            .children(metadata_overlay)
            .children(motion::next_frame(moving || springs || fading)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_and_ultrawide_hero_geometry() {
        assert_eq!(dimensions(956., 576.), (535., 24., 40.));
        assert_eq!(dimensions(3840., 1080.), (1080., 120., 192.));
        // Everything between the two shapes is in proportion, from 16:9 on.
        assert_eq!(dimensions(1920., 1080.), (640., 32., 40.));
        assert_eq!(dimensions(2880., 1080.), (860., 76., 116.));
    }

    #[test]
    fn colors_mix_channel_by_channel() {
        assert_eq!(mixed(0x000000, 0xff8040, 0.5), 0x804020);
        assert_eq!(mixed(0x123456, 0xff8040, 0.), 0x123456);
    }
}
