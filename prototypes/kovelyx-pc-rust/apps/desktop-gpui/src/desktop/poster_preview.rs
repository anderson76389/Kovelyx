//! Release desktop poster preview. Merely hovering never fetches new catalog metadata, sends
//! tracking events, changes a watched flag, or opens a browser. Artwork shares the guarded cache.
use super::{
    dialog::{self, words},
    view::{col, row},
    *,
};
use crate::locale::tr;
use gpui::{Bounds, Div, FontWeight, ObjectFit, Pixels, Role, Stateful, canvas, div, px, rgb};
use nuvio_core::ui_text::marker;
use std::{cell::Cell, rc::Rc};
#[derive(Default)]
pub(super) struct Preview {
    sequence: u64,
    selection: Option<(MetaPreview, Bounds<Pixels>)>,
    anchor_hovered: bool,
    card_hovered: bool,
    shown: bool,
    saved: Option<bool>,
    watched: Option<bool>,
    busy: bool,
}
impl Preview {
    pub(super) fn clear(&mut self) {
        let seq = self.sequence.wrapping_add(1);
        *self = Self::default();
        self.sequence = seq;
    }
    pub(super) fn is_shown(&self) -> bool {
        self.shown
    }
    pub(super) fn dismiss(&mut self) -> bool {
        let was = self.shown;
        if was {
            self.clear()
        }
        was
    }
    /// The title whose trailer is wanted: the one the pointer is on, from before its preview opens.
    pub(super) fn trailer(&self, a: &Desktop) -> Option<&MetaPreview> {
        let style = &a.data.as_ref()?.poster;
        let wanted = style.hover_preview_enabled && style.hover_preview_trailer_enabled;
        let (item, _) = self.selection.as_ref()?;
        (wanted && (self.anchor_hovered || self.shown)).then_some(item)
    }
    fn same(&self, item: &MetaPreview) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|(m, _)| m.id == item.id && m.kind == item.kind)
    }
}
pub(super) fn attach(
    card: Stateful<Div>,
    item: Rc<MetaPreview>,
    a: &Desktop,
    cx: &Context<Player>,
) -> Stateful<Div> {
    if !a.data.as_ref().is_some_and(|d| d.poster.hover_preview_enabled) {
        return card;
    }
    let motion_item = item.clone();
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let measure = bounds.clone();
    let motion_bounds = bounds.clone();
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let key = item.stable_key();
    card.relative()
        .child(
            canvas(
                move |b, _, _| {
                    measure.set(Some(b));
                    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
                    proof::record(&key, b);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
        .on_mouse_move(cx.listener(move |v, _, _, cx| {
            if let Some(b) = motion_bounds.get() {
                v.poster_anchor(&motion_item, b, true, cx)
            }
        }))
        .on_hover(cx.listener(move |v, entered, _, cx| {
            if let Some(b) = bounds.get() {
                v.poster_anchor(&item, b, *entered, cx)
            }
        }))
}
#[derive(Clone, Copy)]
enum Action {
    Save,
    Watched,
}
impl Player {
    fn poster_anchor(
        &mut self,
        item: &MetaPreview,
        b: Bounds<Pixels>,
        entered: bool,
        cx: &mut Context<Self>,
    ) {
        let entered = entered && !crate::pointer::is_finger();
        let a = self.app();
        let Some(data) = a.data.as_ref() else { return };
        if !data.poster.hover_preview_enabled {
            return;
        }
        let delay = data.poster.hover_preview_open_delay_millis.clamp(500, 5000) as u64;
        let h = &mut a.preview;
        if !entered {
            if h.same(item) {
                h.anchor_hovered = false;
                self.poster_maybe_close(cx)
            }
            return;
        }
        if h.same(item) && (h.anchor_hovered || h.shown) {
            h.anchor_hovered = true;
            return;
        }
        h.clear();
        h.selection = Some((item.clone(), b));
        h.anchor_hovered = true;
        let token = h.sequence;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            weak.update(cx, |v, cx| {
                let a = v.app();
                if a.preview.sequence != token || !a.preview.anchor_hovered {
                    return;
                }
                a.preview.shown = true;
                cx.notify();
                v.poster_read_badges(token, cx);
            })
            .ok();
        })
        .detach();
    }
    pub(super) fn poster_read_badges(&mut self, token: u64, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(d) = a.data.clone() else { return };
        let Some((m, _)) = &a.preview.selection else {
            return;
        };
        let (kind, id) = (m.kind.clone(), m.id.clone());
        let job = rt().spawn_blocking(move || -> Result<(bool, bool)> {
            Ok((d.is_saved(&kind, &id)?, d.poster_watched(&kind, &id)))
        });
        cx.spawn(async move |weak, cx| {
            if let Ok(Ok((saved, watched))) = job.await {
                weak.update(cx, |v, cx| {
                    let h = &mut v.app().preview;
                    if h.sequence == token {
                        h.saved = Some(saved);
                        h.watched = Some(watched);
                        cx.notify()
                    }
                })
                .ok();
            }
        })
        .detach();
    }
    fn poster_maybe_close(&mut self, cx: &mut Context<Self>) {
        let h = &mut self.app().preview;
        if h.anchor_hovered || h.card_hovered {
            return;
        }
        if !h.shown {
            h.clear();
            return;
        }
        let token = h.sequence;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(120)).await;
            weak.update(cx, |v, cx| {
                let h = &mut v.app().preview;
                if h.sequence == token && !h.anchor_hovered && !h.card_hovered {
                    h.clear();
                    cx.notify()
                }
            })
            .ok();
        })
        .detach();
    }
    fn poster_action(&mut self, act: Action, cx: &mut Context<Self>) {
        let a = self.app();
        let h = &mut a.preview;
        if h.busy || !h.shown {
            return;
        }
        let Some((m, _)) = h.selection.clone() else { return };
        let Some(d) = a.data.clone() else { return };
        let Some(saved) = h.saved else { return };
        let token = h.sequence;
        if matches!(act, Action::Save) {
            // It asks first when more than the saved title would go.
            self.toggle_library(LibraryItem::from_preview(&m, services::now()), saved, cx);
            return;
        }
        h.busy = true;
        cx.notify();
        let job = rt().spawn(async move { d.toggle_poster_watched(&m).await });
        cx.spawn(async move |weak, cx| {
            let failed = || Err(marker("tracking_lists_update_failed"));
            let res = job.await.unwrap_or_else(|_| failed());
            weak.update(cx, |v, cx| {
                let a = v.app();
                if a.preview.sequence != token {
                    return;
                }
                a.preview.busy = false;
                if let Err(message) = res {
                    a.notice = Some(message)
                }
                v.poster_read_badges(token, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
fn control(
    id: &'static str,
    label: &'static str,
    cx: &Context<Player>,
    call: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let control = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .reach(cx)
        .h(px(40.))
        .flex()
        .items_center()
        .justify_center()
        .focus_visible(|control| control.border_2().border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            call(v, cx)
        }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let control = control.relative().child(
        canvas(|_, _, _| (), move |b, _, _, _| proof::record(id, b))
            .absolute()
            .inset_0(),
    );
    control
}
/// `DetailIconAction`: filled once it is on.
fn icon_action(control: Stateful<Div>, icon: &'static str, on: bool, a: &Desktop) -> Stateful<Div> {
    let ground = shell::colors(a);
    let (ground, card) = (
        ground.background.to_rgb_u32(),
        ground.background_card.to_rgb_u32(),
    );
    let (fill, ink) = if on {
        (dialog::TEXT, ground)
    } else {
        (card, dialog::TEXT)
    };
    control
        .flex_none()
        .w(px(40.))
        .rounded_full()
        .bg(rgb(fill))
        .child(gpui::svg().path(icon).size(px(21.)).text_color(rgb(ink)))
}
fn place(anchor: Bounds<Pixels>, width: f32, height: f32, w: f32, h: f32) -> (f32, f32) {
    let x = f32::from(anchor.left()) + (f32::from(anchor.size.width) - w) / 2.;
    (
        // It takes all of a narrow window.
        x.max(16.).min(width - w - 16.).max(0.).max((width - w).min(16.)),
        (f32::from(anchor.top()) - 24.).clamp(16., (height - h - 16.).max(16.)),
    )
}
pub(super) fn overlay(
    a: &Desktop,
    (width, height): (f32, f32),
    window: &Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let h = &a.preview;
    if !h.shown {
        return None;
    }
    let (m, b) = h.selection.as_ref()?;
    let data = a.data.as_ref()?;
    let w = width.min(420.);
    let art_h = ((w - 2.) * 9. / 16.).min((height - 145.).max(80.));
    let desc = m.description.as_deref().filter(|s| !s.trim().is_empty());
    let genres = m
        .genres
        .iter()
        .take(3)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" • ");
    // `previewMetadataLine`.
    let mut kind = m.kind.chars();
    let kind = kind
        .next()
        .map(|first| first.to_uppercase().chain(kind).collect::<String>());
    let given = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    let released = given(&m.release_info).map(|raw| crate::locale_format::release_date(cx, &raw));
    let rating = given(&m.imdb_rating);
    let rating = rating.map(|rating| format!("{} {}", tr(cx, "source_imdb", "IMDb"), rating.trim()));
    let meta: Vec<_> = [kind, released, rating].into_iter().flatten().collect();
    // How tall what is under the picture gets, for its place in the window.
    let told = desc.map_or(0, |text| text.chars().count().div_ceil(58).clamp(1, 3));
    let line = lines::height(15.12, 21.6);
    let body_h = 14.
        + lines::height(15.12, 19.44)
        + if genres.is_empty() { 0. } else { 10. + line }
        + match told {
            0 => 0.,
            told => 10. + line + 21.6 * (told - 1) as f32,
        }
        + 12.
        + 40.
        + 18.;
    let (x, y) = place(*b, width, height, w, art_h + body_h);
    let shade = shell::colors(a).background.to_rgb_u32();
    let top = gpui::Corners {
        top_left: px(15.),
        top_right: px(15.),
        bottom_left: px(0.),
        bottom_right: px(0.),
    };
    let mut art = div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(art_h))
        .rounded_t(px(15.))
        .bg(rgb(shell::colors(a).background_elevated.to_rgb_u32()));
    let own = a.own_title(m);
    let picture = a.own_or(own.as_ref(), m, 640, |m| {
        m.banner.as_deref().or(m.poster.as_deref())
    });
    if let Some((cache, url)) = data.images.as_ref().zip(picture) {
        art = art.child(
            a.artwork
                .playing(art::Plays::Always)
                .fitted_corners(cache.clone(), url.to_owned(), 640, top, ObjectFit::Cover)
                .absolute()
                .inset_0()
                .size_full(),
        )
    }
    let trailer = &a.home.trailer_preview;
    let mut fading = false;
    if trailer.key.as_deref() == Some(super::trailer::card_key(m).as_str()) {
        trailer.fit_now(w - 2., art_h, window.scale_factor(), true);
        let (share, moving) = trailer.share_now(cx);
        fading = moving;
        let frame = trailer.rounded_piece(art_h, top);
        art = art.children(frame.map(|frame| {
            let frame = frame.absolute().inset_0().size_full();
            div().absolute().inset_0().opacity(share).child(frame)
        }));
    }
    // The picture stays clear down to 57 %, then fades behind the text.
    art = art.child(super::shade::down(
        shade,
        &[(0., 0.), (0.57, 0.078), (1., 0.933)],
        0.,
    ));
    if let Some((cache, url)) = data.images.as_ref().zip(a.artwork.logo_url(m.logo.as_ref(), 360)) {
        art = art.child(
            a.artwork
                .logo(cache.clone(), url.clone(), 360)
                .absolute()
                .left(px(18.))
                .bottom(px(14.))
                .w(px(180.))
                .h(px(52.)),
        );
    } else {
        art = art.child(
            div()
                .absolute()
                .left(px(18.))
                .right(px(18.))
                .bottom(px(16.))
                .lines(26. * dialog::SCALE, 30. * dialog::SCALE)
                .font_weight(FontWeight::BOLD)
                .line_clamp(2)
                .child(m.name.clone()),
        )
    }
    // `NuvioPosterWatchedOverlay`.
    let colors = shell::colors(a);
    let art = art.children((h.watched == Some(true)).then(|| {
        let ink = rgb(colors.on_secondary.to_rgb_u32());
        div()
            .absolute()
            .top(px(10.))
            .right(px(10.))
            .size(px(20.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rgb(colors.secondary.to_rgb_u32()))
            .child(gpui::svg().path("material:check").size(px(12.)).text_color(ink))
    }));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let art = art.child(
        canvas(
            |bounds, _, _| proof::record("preview artwork", bounds),
            |_, _, _, _| (),
        )
        .absolute()
        .inset_0(),
    );
    let key = (m.kind.clone(), m.id.clone());
    let details = key.clone();
    let ink = rgb(colors.on_secondary.to_rgb_u32());
    let text = tr(cx, "home_view_details", "View Details");
    let details = control("poster-view", text, cx, move |v, cx| {
        v.app().preview.clear();
        v.open_details(details.0.clone(), details.1.clone(), cx)
    })
    .flex_1()
    .min_w_0()
    .px(px(16.))
    .gap(px(8.))
    .rounded(px(16.))
    .bg(rgb(colors.secondary.to_rgb_u32()))
    .text_color(ink)
    .font_weight(FontWeight::SEMIBOLD)
    .child(words(14., 18.).truncate().child(text))
    .child(
        gpui::svg()
            .path("material:arrowForward")
            .size(px(16.))
            .text_color(ink),
    );
    let mut actions = row().mt(px(2.)).gap(px(10.)).child(details);
    if let Some(watched) = h.watched {
        let (label, icon) = if watched {
            (
                tr(cx, "hero_mark_unwatched", "Mark as unwatched"),
                "material:checkCircle",
            )
        } else {
            (
                tr(cx, "hero_mark_watched", "Mark as watched"),
                "material:checkCircleOutline",
            )
        };
        let button = control("poster-watched", label, cx, |v, cx| {
            v.poster_action(Action::Watched, cx)
        });
        actions = actions.child(icon_action(button, icon, watched, a));
    }
    if let Some(saved) = h.saved {
        let (label, icon) = if saved {
            (
                tr(cx, "hero_remove_from_library", "Remove from library"),
                "material:check",
            )
        } else {
            (tr(cx, "hero_add_to_library", "Add to library"), "material:add")
        };
        let button = control("poster-save", label, cx, |v, cx| {
            v.poster_action(Action::Save, cx)
        });
        actions = actions.child(icon_action(button, icon, saved, a));
    }
    let body = col()
        .pt(px(14.))
        .px(px(18.))
        .pb(px(18.))
        .gap(px(10.))
        .child(
            words(14., 18.)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .truncate()
                .child(meta.join(" • ")),
        )
        .children((!genres.is_empty()).then(|| {
            words(14., 20.)
                .text_color(rgb(dialog::MUTED))
                .truncate()
                .child(genres)
        }))
        .children(desc.map(|text| {
            words(14., 20.)
                .text_color(rgb(dialog::TEXT))
                .line_clamp(3)
                .text_ellipsis()
                .child(text.to_owned())
        }))
        .child(actions);
    Some(
        col()
            .id("poster-preview")
            .occlude()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .max_h(px((height - 32.).max(128.)))
            .gap_0()
            .rounded(px(16.))
            .border_1()
            .border_color(rgb(0x3a4040))
            .overflow_hidden()
            .bg(rgb(shade))
            .shadow_lg()
            .on_hover(cx.listener(|v, over, _, cx| {
                v.app().preview.card_hovered = *over;
                if !over {
                    v.poster_maybe_close(cx)
                }
            }))
            .on_scroll(cx.listener(|v, _, _, cx| {
                v.app().preview.clear();
                cx.notify()
            }))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.app().preview.clear();
                v.open_details(key.0.clone(), key.1.clone(), cx)
            }))
            .child(art)
            .child(body)
            .children(motion::next_frame(fading)),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_bounds_stay_inside_small_and_large_windows() {
        let b = Bounds::new(gpui::point(px(880.), px(670.)), gpui::size(px(144.), px(216.)));
        assert_eq!(place(b, 1024., 768., 420., 340.), (588., 412.));
        let b = Bounds::new(gpui::point(px(3.), px(2.)), gpui::size(px(144.), px(216.)));
        assert_eq!(place(b, 640., 480., 420., 340.), (16., 16.));
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
#[path = "poster_proof.rs"]
pub(super) mod proof;
