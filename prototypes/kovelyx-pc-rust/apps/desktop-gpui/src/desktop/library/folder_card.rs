//! The folders of a collection as cards (`HomeCollectionRowSection.kt`, `CollectionFolderCard`).
use super::super::{Lines, art::Plays, motion, near, poster_card, shell, spatial, view::home_shelf};
use super::*;
use gpui::{ElementId, SharedString};

const TEXT: f32 = 1.08;
const GAP: f32 = 10.;

fn given(url: Option<&String>) -> Option<&str> {
    url.map(|url| url.trim()).filter(|url| !url.is_empty())
}

/// `collectionFolderCardLayers`: the still cover, and the moving one with whether it always plays.
fn layers(folder: &CollectionFolder) -> (Option<&str>, Option<(&str, bool)>) {
    let still = given(folder.cover_image_url.as_ref());
    let moving = given(folder.focus_gif_url.as_ref()).filter(|_| folder.mobile_focus_gif_enabled);
    (still, moving.map(|url| (url, still.is_none())))
}

/// `collectionFolderCardSize`: as wide as the shelf's posters, or as its wide cards.
fn size(shape: &str, poster: i32, landscape: bool) -> (f32, f32) {
    let base = (poster as f32 * 1.4).round();
    let is = |name: &str| shape.eq_ignore_ascii_case(name);
    if landscape || is("landscape") || is("wide") {
        (base * 180. / 110., 1.77)
    } else if is("square") {
        (base, 1.)
    } else {
        (base, 0.675)
    }
}

/// The size of a folder's card, and its width over its height.
fn shape(folder: &CollectionFolder, a: &Desktop) -> (f32, f32) {
    let style = a.data.as_ref().map(|d| &d.poster);
    size(
        &folder.tile_shape,
        style.map_or(126, |style| style.width_dp),
        style.is_some_and(|style| style.catalog_landscape_mode_enabled),
    )
}

/// The folders of a collection, of which only the ones near the window are drawn.
pub(super) fn cards(
    list: &Arc<Vec<Collection>>,
    n: usize,
    (width, pad): (f32, f32),
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let c = &list[n];
    let key = super::super::home_scroll::ShelfKey::Collection(c.id.clone());
    let offset = -f32::from(a.home.shelf_scroll.handle(key.clone()).offset().x);
    let widths = c.folders.iter().map(|folder| shape(folder, a).0);
    let near = near::cards(offset, width, (pad, GAP), widths);
    let mut cards = div()
        .flex()
        .items_start()
        .gap(px(GAP))
        .pl(px(pad + near.before))
        .pr(px(pad + near.after));
    for i in near.cards {
        cards = cards.child(card(list, (n, i), a, cx));
    }
    div().child(home_shelf(("collection-shelf", n + 1), key, cards, pad, a, cx))
}

fn card(
    list: &Arc<Vec<Collection>>,
    (n, i): (usize, usize),
    a: &Desktop,
    cx: &Context<Player>,
) -> gpui::Stateful<Div> {
    let c = &list[n];
    let folder = &c.folders[i];
    let place = (n + 1, i);
    let style = a.data.as_ref().map(|d| &d.poster);
    let (width, ratio) = shape(folder, a);
    let height = width / ratio;
    let radius = style.map_or(12., |style| style.corner_radius_dp.clamp(0, 32) as f32);
    let palette = shell::colors(a);
    let key = format!("folder:{}:{}:{}", place.0, c.id, folder.id);
    let (grown, growing) = a.hovers.share(&key, cx);
    let growth = poster_card::GROWTH * grown / 2.;
    let mut cover = div()
        .absolute()
        .left(px(-width * growth))
        .right(px(-width * growth))
        .top(px(-height * growth))
        .bottom(px(-height * growth))
        .rounded(px(radius))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(palette.background_card.to_rgb_u32()));
    let (still, moving) = layers(folder);
    let cache = a.data.as_ref().and_then(|d| d.images.clone());
    if let Some((cache, url)) = cache.clone().zip(still) {
        let picture = a.artwork.panel(cache, url.to_owned(), 512, radius);
        cover = cover.child(picture.absolute().inset_0().size_full());
    } else if moving.is_none() {
        let emoji = given(folder.cover_emoji.as_ref());
        let sign = emoji.map_or_else(
            || {
                let sign = folder.title.chars().take(2).collect::<String>().to_uppercase();
                div()
                    .text_size(px(24. * TEXT))
                    .text_color(rgb(0x969ca3))
                    .child(sign)
            },
            |emoji| div().text_size(px(36. * TEXT)).child(emoji.to_owned()),
        );
        cover = cover.child(sign);
    }
    if let Some((cache, (url, _))) = cache.zip(moving.filter(|(_, always)| *always || grown > 0.)) {
        let art = a.artwork.playing(Plays::Always);
        let picture = art.panel(cache, url.to_owned(), 512, radius);
        cover = cover.child(picture.absolute().inset_0().size_full());
    }
    cover = cover
        .children(poster_card::depth(
            a,
            radius,
            a.data.as_ref().is_some_and(|d| d.card_depth.posters_enabled),
        ))
        .child(
            a.spatial
                .ring(key.clone(), radius, palette.focus_ring.to_rgb_u32()),
        );
    let shown = list.clone();
    let open = move |v: &mut Player, cx: &mut Context<Player>| {
        v.open_collection_folder(&shown[n], &shown[n].folders[i], cx)
    };
    let clicked = open.clone();
    let card = div()
        .id((
            SharedString::from(format!("collection-folder-{}", place.0)),
            place.1,
        ))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .cursor_pointer()
        .role(Role::Button)
        .aria_label(folder.title.clone())
        .child(div().relative().w_full().h(px(height)).child(cover))
        .when(!folder.hide_title, |card| {
            card.child(
                div()
                    .lines(14. * TEXT, 20. * TEXT)
                    .truncate()
                    .child(folder.title.clone()),
            )
        })
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
    let card = spatial::bare_target(card, key.clone(), a, cx, open);
    let frame = ElementId::from((SharedString::from(key.clone()), 0_usize));
    div()
        .id(frame)
        .flex_none()
        .w(px(width))
        .on_hover(cx.listener(move |v, over: &bool, _, cx| {
            v.app().hovers.enter(&key, *over);
            cx.notify();
        }))
        .children(motion::next_frame(growing))
        .child(card)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(still: Option<&str>, moving: Option<&str>, plays: bool) -> CollectionFolder {
        let raw = serde_json::json!({
            "id": "f", "title": "Folder", "coverImageUrl": still, "focusGifUrl": moving,
            "mobileFocusGifEnabled": plays,
        });
        serde_json::from_value(raw).unwrap()
    }

    #[test]
    fn the_moving_cover_plays_over_the_still_one() {
        assert_eq!(
            layers(&folder(Some("a.png"), Some("b.gif"), true)),
            (Some("a.png"), Some(("b.gif", false)))
        );
        assert_eq!(
            layers(&folder(None, Some("b.gif"), true)),
            (None, Some(("b.gif", true)))
        );
        assert_eq!(layers(&folder(Some("a.png"), Some("b.gif"), false)).1, None);
        assert_eq!(layers(&folder(Some(" "), Some(""), true)), (None, None));
    }

    #[test]
    fn a_card_has_the_size_of_its_shelf() {
        assert_eq!(size("POSTER", 126, false), (176., 0.675));
        assert_eq!(size("square", 126, false), (176., 1.));
        assert_eq!(size("wide", 126, false), (288., 1.77));
        assert_eq!(size("poster", 126, true), (288., 1.77));
    }
}
