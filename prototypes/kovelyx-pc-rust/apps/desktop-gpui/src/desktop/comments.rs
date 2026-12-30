//! Release-style horizontal review cards and modal bottom sheet for Trakt comments.
use super::*;
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use gpui::{
    Div, FocusHandle, FontWeight, KeyDownEvent, Role, SharedString, Stateful, div, px, rgb, rgba, svg,
};
use nuvio_trackers::trakt::{TraktCommentReview, TraktCommentsPage};

const TEXT: f32 = 1.08;
const INK: u32 = 0xf5f7f8;
const MUTED: u32 = 0x969ca3;
/// `MaterialTheme.nuvio.colors.warning`.
const WARNING: u32 = 0xffc857;
/// More than anybody reads, and an answer without an end stops here.
const MOST: usize = 500;

#[derive(Default)]
pub(super) struct Comments {
    rows: Vec<TraktCommentReview>,
    page: u32,
    total: u32,
    /// The page that was asked for last, and what identifies that request.
    loading: Option<u32>,
    token: u64,
    error: Option<String>,
    selected: Option<Sheet>,
}

struct Sheet {
    index: usize,
    revealed: bool,
    focus: FocusHandle,
    previous: Option<FocusHandle>,
}

impl Comments {
    /// What was asked for when the page was left did not arrive.
    pub(super) fn resume(&mut self) {
        if self.loading.take().is_some() && self.rows.is_empty() {
            self.token = 0;
        }
        self.selected = None;
    }

    pub(super) fn modal_open(&self) -> bool {
        self.selected.is_some()
    }

    fn set_page(&mut self, result: Result<TraktCommentsPage>) {
        let first = self.loading.take().is_none_or(|page| page <= 1);
        match result {
            Ok(p) => {
                self.page = p.current_page;
                self.total = p.page_count;
                for mut item in p.items {
                    if self.rows.len() < MOST && !self.rows.iter().any(|old| old.id == item.id) {
                        item.comment = bounded(&item.comment, 16_000);
                        item.author_display_name = bounded(&item.author_display_name, 120);
                        item.author_username = item.author_username.map(|name| bounded(&name, 120));
                        self.rows.push(item);
                    }
                }
            }
            Err(e) if first => self.error = Some(e),
            // The comments that are there stay, and the end of the row does not ask again.
            Err(_) => self.total = self.page,
        }
    }

    fn more(&self) -> bool {
        self.loading.is_none() && self.page > 0 && self.page < self.total && self.rows.len() < MOST
    }
}

/// `sectionHasContent`: the section is there while it loads, and then with comments or an error.
pub(super) fn shown(_: &MetaDetails, a: &Desktop) -> bool {
    let c = &a.comments;
    c.loading.is_some() || !c.rows.is_empty() || c.error.is_some()
}

impl Player {
    /// Loads the first comments of the title on screen, where the profile has any to load.
    pub(super) fn start_comments(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let (Page::Details(m), Some(data)) = (&a.page, &a.data) else {
            return;
        };
        if a.comments.token == 0 && data.offers_comments(&m.kind, &m.id) {
            self.load_comments(1, cx);
        }
    }

    fn load_comments(&mut self, page: u32, cx: &mut Context<Self>) {
        static REQUESTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let a = self.app();
        let Page::Details(title) = a.page.clone() else {
            return;
        };
        let Some(data) = a.data.clone() else { return };
        let token = REQUESTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let c = &mut a.comments;
        if c.loading.is_some() {
            return;
        }
        c.loading = Some(page);
        c.token = token;
        c.error = None;
        let read = rt().spawn(async move { data.trakt_comments(&title.kind, &title.id, page).await });
        cx.spawn(async move |this, cx| {
            let result = read
                .await
                .unwrap_or_else(|_| Err("Could not load Trakt comments.".into()));
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut().filter(|a| a.comments.token == token) {
                    a.comments.set_page(result);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_comment(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let a = self.app();
        if !matches!(a.page, Page::Details(_)) || a.comments.rows.get(index).is_none() {
            return;
        }
        let focus = cx.focus_handle();
        let previous = window.focused(cx);
        focus.focus(window, cx);
        a.preview.clear();
        a.comments.selected = Some(Sheet {
            index,
            revealed: false,
            focus,
            previous,
        });
        cx.notify();
    }

    pub(super) fn dismiss_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(sheet) = self.app().comments.selected.take() else {
            return false;
        };
        sheet
            .previous
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
        cx.notify();
        true
    }

    fn comment_step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let c = &mut self.app().comments;
        let Some(sheet) = c.selected.as_mut() else { return };
        if let Some(i) = sheet
            .index
            .checked_add_signed(delta)
            .filter(|i| *i < c.rows.len())
        {
            sheet.index = i;
            sheet.revealed = false;
            sheet.focus.focus(window, cx);
            cx.notify();
            // Reading on asks for more, as going along the row does.
            if i + 3 >= c.rows.len() && c.more() {
                let next = c.page + 1;
                self.load_comments(next, cx);
            }
        }
    }

    fn comment_keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match key {
            "escape" => {
                self.dismiss_comment(window, cx);
            }
            "left" => self.comment_step(-1, window, cx),
            "right" => self.comment_step(1, window, cx),
            "tab" if !event.keystroke.modifiers.control && !event.keystroke.modifiers.platform => {
                let Some(focus) = self.app().comments.selected.as_ref().map(|s| s.focus.clone()) else {
                    return;
                };
                if event.keystroke.modifiers.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
                if !focus.contains_focused(window, cx) {
                    focus.focus(window, cx);
                }
            }
            _ => return,
        };
        cx.stop_propagation();
    }
}

fn bounded(value: &str, max: usize) -> String {
    let mut chars = value.chars();
    let mut text: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        text.push('…');
    }
    text
}

/// What may be read before the reader asks for the spoiler; `None` hides it.
fn readable(c: &TraktCommentReview, revealed: bool) -> Option<String> {
    (!c.has_spoiler_content || revealed).then(|| bounded(&c.comment, 16_000))
}

fn note(size: f32, line: f32) -> Div {
    div().lines(size * TEXT, line * TEXT).text_color(rgb(MUTED))
}

fn chip(a: &Desktop, cx: &gpui::App) -> Div {
    note(11., 16.)
        .flex_none()
        .self_start()
        .px(px(10.))
        .around(4.)
        .rounded_full()
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .font_weight(FontWeight::MEDIUM)
        .child(tr(cx, "detail_comments_badge_review", "Review"))
}

/// The rating, if there is one, and the likes.
fn votes(c: &TraktCommentReview, cx: &gpui::App) -> Div {
    let rating = c
        .rating
        .filter(|n| (1..=10).contains(n))
        .map(|n| text(cx, "detail_comments_badge_rating", "%1$d/10", &[Arg::Number(n)]));
    let likes = text(
        cx,
        "detail_comments_likes",
        "%1$d likes",
        &[Arg::Number(c.likes.max(0))],
    );
    note(12., 14.)
        .flex()
        .flex_none()
        .gap(px(8.))
        .font_weight(FontWeight::SEMIBOLD)
        .children(rating)
        .child(div().min_w_0().truncate().child(likes))
}

fn card(review: &TraktCommentReview, index: usize, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let palette = shell::colors(a);
    let card = palette.background_card.to_rgb_u32();
    let name = review.author_display_name.clone();
    let body = readable(review, false);
    let hidden = body.is_none();
    let body = body.unwrap_or_else(|| {
        tr(
            cx,
            "detail_comments_spoiler_card",
            "This comment contains spoilers.",
        )
        .to_owned()
    });
    div()
        .id(("trakt-comment", index))
        .role(Role::Button)
        .aria_label(name.clone())
        .reach(cx)
        .cursor_pointer()
        .flex_none()
        .w(px(340.))
        .h(px(210.))
        .rounded(px(16.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .bg(rgba(card << 8 | 128))
        .hover(|e| e.bg(rgba(card << 8 | 200)))
        .focus_visible(|e| e.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
        .child(
            div()
                .flex_none()
                .truncate()
                .lines(14. * TEXT, 20. * TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .children(review.review.then(|| chip(a, cx)))
        .child(
            note(14., 20.)
                .min_h_0()
                .line_clamp(if review.review { 4 } else { 5 })
                .text_ellipsis()
                .when(hidden, |body| body.text_color(rgb(WARNING)))
                .child(body),
        )
        .child(votes(review, cx).opacity(0.7))
        .on_click(cx.listener(move |v, _, w, cx| v.open_comment(index, w, cx)))
}

/// `LoadingCommentCard`.
fn blank(started: Instant) -> Div {
    let bone = |w: f32, h: f32| {
        div()
            .flex_none()
            .w(px(w))
            .h(px(h))
            .child(hero_placeholder::skeleton(6., started, true))
    };
    div()
        .flex_none()
        .w(px(340.))
        .h(px(210.))
        .rounded(px(16.))
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .bg(rgb(0x1d1b20))
        .child(bone(96., 14.))
        .child(div().h(px(6.)))
        .child(bone(308., 12.))
        .child(bone(290., 12.))
        .child(bone(209., 12.))
        .child(div().flex_1())
        .child(bone(64., 10.))
}

/// The row of comments, which goes on by itself towards its end.
pub(super) fn section(a: &Desktop, pad: f32, cx: &Context<Player>) -> Div {
    let c = &a.comments;
    if let Some(error) = &c.error {
        return div()
            .px(px(pad))
            .flex()
            .flex_col()
            .items_start()
            .gap(px(10.))
            .child(note(14., 20.).child(error.clone()))
            .child(
                pill("trakt-load", tr(cx, "action_retry", "Retry").into(), a, cx)
                    .on_click(cx.listener(|v, _, _, cx| v.load_comments(1, cx))),
            );
    }
    let started = a.details_ui.started(cx);
    let mut cards = div().flex().gap(px(12.)).px(px(pad));
    if c.loading == Some(1) {
        cards = cards.children((0..3).map(|_| blank(started)));
    } else {
        cards = cards
            .children(c.rows.iter().enumerate().map(|(i, item)| card(item, i, a, cx)))
            .children(c.loading.map(|_| blank(started)));
    }
    let rows = &a.details_ui.rows;
    let key = home_scroll::ShelfKey::Collection("title-comments".into());
    let handle = rows.handle(key.clone());
    let count = c.rows.len();
    let more = c.more().then(|| {
        let (player, next) = (cx.weak_entity(), c.page + 1);
        gpui::canvas(
            |_, _, _| (),
            move |_, (), _, cx| {
                // Within three cards of the end.
                let seen = -f32::from(handle.offset().x) + f32::from(handle.bounds().size.width) - pad;
                if seen >= (count.saturating_sub(3) as f32) * 352. {
                    let player = player.clone();
                    cx.defer(move |cx| {
                        let _ = player.update(cx, |v, cx| v.load_comments(next, cx));
                    });
                }
            },
        )
        .absolute()
        .size_0()
    });
    div().children(more).child(a.details_ui.rows.shelf(
        "title-comments",
        key,
        cards,
        &a.series_ui.page_scroll,
        pad,
        shell::colors(a).background_card.to_rgb_u32(),
        cx.listener(|_, _, _, cx| cx.notify()),
    ))
}

fn pill(id: &'static str, label: SharedString, a: &Desktop, cx: &gpui::App) -> Stateful<Div> {
    let palette = shell::colors(a);
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .reach(cx)
        .cursor_pointer()
        .min_h(px(40.))
        .px(px(24.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .hover(|e| e.bg(rgb(0x2c2c2c)))
        .focus_visible(|e| e.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
        .text_size(px(14. * TEXT))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

/// One of the two arrows of the sheet; without a comment on its side it rests.
fn arrow(delta: isize, there: bool, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let card = shell::colors(a).background_card.to_rgb_u32();
    let (id, label, icon) = if delta < 0 {
        (
            "trakt-prev",
            tr(cx, "action_previous", "Previous"),
            "material:chevronLeft",
        )
    } else {
        (
            "trakt-next",
            tr(cx, "action_next", "Next"),
            "material:chevronRight",
        )
    };
    let alpha = if there { 255 } else { 77 };
    let button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .size(px(36.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(card << 8 | alpha))
        .child(svg().path(icon).size(px(20.)).text_color(rgba(INK << 8 | alpha)));
    if !there {
        return button;
    }
    button
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|e| e.border_2().border_color(rgb(INK)))
        .on_click(cx.listener(move |v, _, w, cx| v.comment_step(delta, w, cx)))
}

/// `CommentDetailSheet`.
pub(super) fn overlay(a: &Desktop, height: f32, cx: &Context<Player>) -> Option<Stateful<Div>> {
    if !matches!(a.page, Page::Details(_)) {
        return None;
    }
    let c = &a.comments;
    let s = c.selected.as_ref()?;
    let item = c.rows.get(s.index)?;
    let palette = shell::colors(a);
    let author = div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .lines(16. * TEXT, 20. * TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .child(item.author_display_name.clone()),
        )
        .children(
            item.author_username
                .as_ref()
                .map(|name| note(12., 16.).truncate().child(format!("@{name}"))),
        );
    let pager = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .child(arrow(-1, s.index > 0, a, cx))
        .child(note(12., 14.).font_weight(FontWeight::SEMIBOLD).child(format!(
            "{} / {}",
            s.index + 1,
            c.rows.len()
        )))
        .child(arrow(1, s.index + 1 < c.rows.len(), a, cx));
    let body = div()
        .id(("trakt-comment-body", s.index))
        .overflow_y_scroll()
        .min_h_0()
        .max_h(px(height * 0.55))
        .text_size(px(15. * TEXT))
        .line_height(px(24. * TEXT));
    let body = match readable(item, s.revealed) {
        Some(comment) => body.child(comment),
        None => {
            let hidden = tr(
                cx,
                "detail_comments_spoiler_hidden_sheet",
                "This comment contains spoilers and has been hidden.",
            );
            body.child(
                div()
                    .id("trakt-reveal")
                    .role(Role::Button)
                    .aria_label(hidden)
                    .reach(cx)
                    .cursor_pointer()
                    .text_color(rgb(WARNING))
                    .focus_visible(|e| e.underline())
                    .child(hidden)
                    .on_click(cx.listener(|v, _, w, cx| {
                        if let Some(sheet) = v.app().comments.selected.as_mut() {
                            sheet.revealed = true;
                            sheet.focus.focus(w, cx);
                            cx.notify();
                        }
                    })),
            )
        }
    };
    let date = item
        .created_at
        .as_ref()
        .map(|date| date.chars().take(10).collect::<String>());
    let footer = div()
        .flex()
        .justify_between()
        .child(votes(item, cx))
        .children(date.map(|date| note(12., 14.).font_weight(FontWeight::SEMIBOLD).child(date)));
    let sheet = div()
        .id("trakt-sheet")
        .role(Role::Dialog)
        .aria_label(tr(cx, "detail_comments_title", "Comments"))
        .track_focus(&s.focus)
        .tab_group()
        .tab_stop(false)
        .on_key_down(cx.listener(SelfKeys::handle))
        .occlude()
        .w_full()
        .max_w(px(620.))
        .flex()
        .flex_col()
        .gap(px(16.))
        .rounded(px(28.))
        .border_1()
        .border_color(rgba(0xffffff1a))
        .bg(rgb(palette.background_elevated.to_rgb_u32()))
        .px(px(20.))
        .pt(px(12.))
        .pb(px(32.))
        .child(
            div()
                .mx_auto()
                .w(px(36.))
                .h(px(4.))
                .rounded_full()
                .bg(rgb(0x3a4040)),
        )
        .child(div().flex().items_center().child(author).child(pager))
        .children(item.review.then(|| chip(a, cx)))
        .child(body)
        .child(footer);
    Some(
        div()
            .id("trakt-modal")
            .absolute()
            .inset_0()
            .occlude()
            .child(
                div()
                    .id("trakt-scrim")
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x0000008f))
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.dismiss_comment(w, cx);
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(10.))
                    .px(px(10.))
                    .flex()
                    .justify_center()
                    .child(sheet),
            ),
    )
}

struct SelfKeys;
impl SelfKeys {
    fn handle(v: &mut Player, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Player>) {
        v.comment_keys(event, w, cx);
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl Player {
    pub(super) fn fixture_comments(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let item = |id, has_spoiler_content, comment: &str| TraktCommentReview {
            id,
            author_display_name: "Fixture reader".into(),
            author_username: Some("fixture-reader".into()),
            comment: comment.into(),
            spoiler: false,
            contains_inline_spoilers: has_spoiler_content,
            has_spoiler_content,
            review: true,
            likes: 3,
            rating: Some(8),
            created_at: None,
            updated_at: None,
        };
        self.app().comments.set_page(Ok(TraktCommentsPage {
            items: vec![
                item(1, true, "Synthetic spoiler"),
                item(2, false, "Ordinary fixture"),
            ],
            current_page: 1,
            page_count: 1,
            item_count: 2,
        }));
        self.open_comment(0, w, cx);
    }

    pub(super) fn fixture_comment_state(&mut self) -> Option<(usize, bool)> {
        self.app()
            .comments
            .selected
            .as_ref()
            .map(|s| (s.index, s.revealed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_goes_on_until_the_last_page() {
        let page = |current_page, id| {
            Ok(TraktCommentsPage {
                items: vec![TraktCommentReview {
                    id,
                    author_display_name: "Fixture".into(),
                    author_username: None,
                    comment: "Text".into(),
                    spoiler: false,
                    contains_inline_spoilers: false,
                    has_spoiler_content: false,
                    review: false,
                    likes: 0,
                    rating: None,
                    created_at: None,
                    updated_at: None,
                }],
                current_page,
                page_count: 3,
                item_count: 3,
            })
        };
        let mut c = Comments {
            loading: Some(1),
            ..Default::default()
        };
        c.set_page(page(1, 1));
        assert!(c.more() && c.loading.is_none());
        c.loading = Some(2);
        assert!(!c.more());
        c.set_page(page(2, 1));
        assert_eq!(c.rows.len(), 1);
        c.loading = Some(3);
        c.set_page(Err("offline".into()));
        assert!(!c.more() && c.error.is_none() && c.rows.len() == 1);
        let mut c = Comments {
            loading: Some(1),
            ..Default::default()
        };
        c.set_page(Err("offline".into()));
        assert_eq!(c.error.as_deref(), Some("offline"));
    }

    #[test]
    fn neither_inline_nor_full_spoiler_text_can_enter_a_card_before_reveal() {
        for inline in [false, true] {
            let item = TraktCommentReview {
                id: 1,
                author_display_name: "Fixture".into(),
                author_username: None,
                comment: "SECRET ENDING".into(),
                spoiler: !inline,
                contains_inline_spoilers: inline,
                has_spoiler_content: true,
                review: true,
                likes: 0,
                rating: None,
                created_at: None,
                updated_at: None,
            };
            assert_eq!(readable(&item, false), None);
            assert_eq!(readable(&item, true).as_deref(), Some("SECRET ENDING"));
        }
    }
}
