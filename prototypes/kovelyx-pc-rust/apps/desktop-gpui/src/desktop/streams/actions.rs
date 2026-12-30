//! What opens over the streams list: the menu of a result and the P2P question.
use super::*;
use crate::desktop::dialog::{self, Answer, Question};
use gpui::{ClipboardItem, FocusHandle, Pixels, Point, Stateful, svg};

/// `contextMenuAxis` margins and the menu's fixed measures.
const EDGE: f32 = 8.;
const MENU_WIDTH: f32 = 244.;
const ITEM: f32 = 38.;

/// A torrent the user chose while P2P is off.
pub(in crate::desktop) struct Consent {
    pub(super) meta: Arc<MetaDetails>,
    pub(super) video: String,
    pub(super) row: StreamItem,
    pub(super) start: (Option<i64>, bool),
    pub(super) automatic: bool,
    pub(super) focus: FocusHandle,
}

/// The pointer, flipped before the edge and clamped into the window.
fn axis(pointer: f32, extent: f32, window: f32) -> f32 {
    let furthest = (window - extent - EDGE).max(EDGE);
    let preferred = if pointer + extent <= window - EDGE {
        pointer
    } else {
        pointer - extent
    };
    preferred.clamp(EDGE, furthest)
}

impl Desktop {
    fn consent(&self) -> Option<&Consent> {
        let consent = self.stream_page.consent.as_ref()?;
        let Page::Streams { meta, video, .. } = &self.page else {
            return None;
        };
        (Arc::ptr_eq(meta, &consent.meta) && *video == consent.video).then_some(consent)
    }

    /// Something of this page owns the input.
    pub(in crate::desktop) fn stream_modal(&self) -> bool {
        matches!(self.page, Page::Streams { .. }) && (self.stream_menu.is_some() || self.consent().is_some())
    }
}

impl Player {
    pub(super) fn open_stream_menu(
        &mut self,
        binding: &BoundRow,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let a = self.app();
        if binding.current(a, false).is_none() {
            return;
        }
        a.stream_menu = Some(binding.witness.index());
        a.stream_page.menu_at = at;
        focus.focus(window, cx);
        a.stream_page.menu_focus = Some(focus);
        cx.notify();
    }

    /// Escape: closes what is over the list before it leaves the list.
    pub(in crate::desktop) fn close_stream_modal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.app().stream_modal() {
            return false;
        }
        if self.app().stream_menu.take().is_none() {
            self.answer_p2p(false, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Asked before the first torrent of a profile.
    pub(super) fn ask_p2p(&mut self, mut consent: Consent, cx: &mut Context<Self>) {
        consent.focus = cx.focus_handle();
        let (focus, window) = (consent.focus.clone(), self.main_window);
        self.app().stream_page.consent = Some(consent);
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| focus.focus(window, cx));
        });
        cx.notify();
    }

    fn answer_p2p(&mut self, enable: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let current = a.consent().is_some();
        let Some(consent) = a.stream_page.consent.take().filter(|_| current) else {
            return;
        };
        if !enable {
            // A torrent chosen automatically gives way to the next match.
            if consent.automatic {
                self.attempt_auto_stream(None, cx);
            }
            cx.notify();
            return;
        }
        let saved = a
            .data
            .as_mut()
            .map_or(Err("The active profile cannot be accessed.".into()), |data| {
                data.set_torrent_enabled(true)
            });
        match saved {
            Err(error) => a.notice = Some(error),
            Ok(()) if consent.automatic => self.retry_auto_stream(consent.row, cx),
            Ok(()) => self.play_row_internal(
                consent.meta,
                consent.video,
                consent.row,
                consent.start,
                Attempt::default(),
                cx,
            ),
        }
        cx.notify();
    }

    /// `copyStreamLink`: a torrent of a debrid account is resolved first.
    fn copy_stream_link(&mut self, binding: &BoundRow, cx: &mut Context<Self>) {
        let a = self.app();
        let Some((meta, video, row)) = binding.current(a, false) else {
            return;
        };
        if let Some(url) = services::network_source(row).or(row.external_open_url()) {
            let url = url.to_owned();
            self.copied_stream_link(url, cx);
            return;
        }
        let episode = meta.videos.iter().find(|e| e.id == video);
        let (season, number) = (episode.and_then(|e| e.season), episode.and_then(|e| e.episode));
        let (row, Some(data)) = (row.clone(), a.data.clone()) else {
            return;
        };
        self.job(
            async move {
                let resolved = data.resolve_debrid(&row, season, number).await?;
                Ok(services::network_source(&resolved).map(str::to_owned))
            },
            cx,
            |v, url, cx| match url {
                Some(url) => v.copied_stream_link(url, cx),
                None => {
                    v.app().notice = Some(
                        crate::locale::tr(cx, "streams_no_direct_link", "No direct stream link available")
                            .into(),
                    );
                }
            },
        );
    }

    fn copied_stream_link(&mut self, url: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url));
        self.app().notice = Some(crate::locale::tr(cx, "streams_link_copied", "Stream link copied").into());
        cx.notify();
    }
}

type Run = fn(&mut Player, &BoundRow, &mut Context<Player>);

fn menu(a: &Desktop, window: &Window, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let index = a.stream_menu?;
    let Page::Streams { meta, video, rows } = &a.page else {
        return None;
    };
    let row = rows.get(index)?;
    let binding = BoundRow::new(a, meta, video, index, row)?;
    let mut items: Vec<(&'static str, &'static str, Run)> = Vec::new();
    items.push((
        "copy",
        crate::locale::tr(cx, "streams_copy_link", "Copy stream link"),
        Player::copy_stream_link,
    ));
    if let Some(text) = crate::desktop::external_player::menu_text(row, &a.external) {
        let label = crate::locale::resource(cx, text, "");
        items.push(("external", label, Player::open_in_other_player));
    }
    if crate::desktop::library::stream_download_offered(row, a) {
        items.push((
            "download",
            crate::locale::tr(cx, "streams_download_file", "Download file"),
            Player::download_listed_stream,
        ));
    }
    let viewport = crate::title_bar::room(window);
    let height = items.len() as f32 * ITEM + 10.;
    let ring = rgb(crate::desktop::shell::colors(a).focus_ring.to_rgb_u32());
    let panel = div()
        .id("stream-actions-menu")
        .role(Role::Menu)
        .absolute()
        .left(px(axis(
            a.stream_page.menu_at.x.into(),
            MENU_WIDTH,
            viewport.width.into(),
        )))
        .top(px(axis(
            a.stream_page.menu_at.y.into(),
            height,
            viewport.height.into(),
        )))
        .w(px(MENU_WIDTH))
        .p(px(4.))
        .occlude()
        .rounded(px(8.))
        .border_1()
        .border_color(rgba(0x9698a48c))
        .bg(dialog::surface(a))
        .text_color(rgb(dialog::TEXT))
        .shadow_lg()
        .children(items.into_iter().map(|(id, label, run)| {
            let binding = binding.clone();
            let icon = match id {
                "external" => "stream-open",
                "download" => "material:download",
                _ => "stream-copy",
            };
            let item = div()
                .id(id)
                .role(Role::MenuItem)
                .aria_label(label)
                .reach(cx)
                .h(px(ITEM))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(5.))
                .border_2()
                .border_color(rgba(0))
                .cursor_pointer()
                .hover(|item| item.bg(rgba(0xf5f7f817)))
                .focus_visible(move |item| item.bg(rgba(0xf5f7f817)).border_color(ring))
                .child(
                    svg()
                        .path(icon)
                        .size(px(17.))
                        .flex_none()
                        .text_color(rgb(dialog::TEXT_SECONDARY)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14. * dialog::SCALE))
                        .line_height(px(20.))
                        .child(label),
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.app().stream_menu = None;
                    v.focus.focus(window, cx);
                    run(v, &binding, cx);
                    cx.notify();
                }));
            #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
            let item = item.relative().child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| {
                        if id == "download" {
                            TEST_DOWNLOAD_ITEM.set(Some(bounds));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            );
            item
        }));
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_stream_modal(window, cx);
    };
    Some(
        div()
            .id("stream-actions-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .when_some(a.stream_page.menu_focus.as_ref(), |layer, focus| {
                layer.track_focus(focus)
            })
            .tab_group()
            .on_click(cx.listener(move |v, _, window, cx| close(v, window, cx)))
            .on_mouse_down(
                gpui::MouseButton::Right,
                cx.listener(move |v, _, window, cx| close(v, window, cx)),
            )
            .child(panel),
    )
}

pub(in crate::desktop) fn overlay(
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let Some(consent) = a.consent() else {
        return menu(a, window, cx);
    };
    let text = |key, fallback| crate::locale::tr(cx, key, fallback).into();
    Some(dialog::dialog(
        Question {
            id: "p2p-consent",
            title: text("p2p_consent_title", "P2P Streaming"),
            message: text(
                "p2p_consent_body",
                "This stream uses peer-to-peer (P2P) technology. Your IP address will be visible to other peers.",
            ),
        },
        &consent.focus,
        Answer {
            label: text("p2p_consent_cancel", "Cancel"),
            run: |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
                v.close_stream_modal(window, cx);
            },
        },
        Answer {
            label: text("p2p_consent_enable", "Enable P2P"),
            run: |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
                v.focus.focus(window, cx);
                v.answer_p2p(true, cx);
            },
        },
        a,
        window,
        cx,
    ))
}

#[cfg(test)]
#[test]
fn the_menu_stays_inside_the_window() {
    assert_eq!(axis(100., 244., 1000.), 100.);
    assert_eq!(
        axis(900., 244., 1000.),
        656.,
        "opens to the left near the right edge"
    );
    assert_eq!(axis(2., 244., 1000.), 8.);
    assert_eq!(axis(150., 244., 260.), 8., "a window narrower than the menu");
}
