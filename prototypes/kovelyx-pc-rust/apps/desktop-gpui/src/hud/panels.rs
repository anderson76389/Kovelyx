//! `stream-info-modal` and the chapters; the other panels are in `rails.rs`.
use super::*;

use super::ink::Ink;
use crate::locale_format::Arg;

impl Player {
    /// Aligning a subtitle file of this computer to the video's own subtitles.
    pub(super) fn local_sync_button(&self, cx: &Context<Self>) -> Option<Div> {
        self.local_sync.media.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(8.))
                .child(caption_style::panel_button(
                    "caption-align-local",
                    "Align local SRT to embedded subtitle timing",
                    "Align local SRT…",
                    false,
                    cx,
                    |v, cx| v.pick_local_sync(cx),
                ))
                .when_some(self.local_sync.message, |column, label| {
                    column.child(div().text_size(px(13.)).text_color(rgba(0xffffff99)).child(label))
                }),
        )
    }

    pub(super) fn choices(&self, panel: Panel, width: f32, height: f32, cx: &Context<Self>) -> Stateful<Div> {
        let info = panel == Panel::Info;
        let overlay = div()
            .id("overlay")
            .absolute()
            .size_full()
            .occlude()
            .bg(rgba(0x00000057))
            .child(div().absolute().size_full().bg(linear_gradient(
                90.,
                linear_color_stop(rgba(0x000000e0), 0.),
                linear_color_stop(rgba(0), if info { 1. } else { 0.82 }),
            )))
            .child(div().absolute().size_full().bg(linear_gradient(
                if info { 0. } else { 180. },
                linear_color_stop(rgba(0x00000099), 0.),
                linear_color_stop(rgba(0), 1.),
            )))
            .on_click(cx.listener(|view, _, _, cx| {
                view.panel = None;
                view.interact(cx);
                cx.stop_propagation();
            }));
        if info {
            return overlay.child(
                div()
                    .id("stream-details")
                    .absolute()
                    .left(px(44.))
                    .bottom(px(20.))
                    .max_w(px((width - 88.).max(0.)))
                    .max_h(px((height - 40.).max(0.)))
                    .overflow_y_scroll()
                    .child(self.stream_details(cx)),
            );
        }
        if panel == Panel::Chapters {
            return overlay.child(self.chapters(width, cx));
        }
        if panel == Panel::Party {
            return overlay.child(self.party_panel(width, cx));
        }
        self.rails(overlay, panel, width, height, cx)
    }

    /// `chaptersModal`, a panel at the right.
    fn chapters(&self, width: f32, cx: &Context<Self>) -> Div {
        use nuvio_player::chapters::index_at;
        let ink = Ink::of(cx);
        let state = &self.output.playback;
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let chapters = &self.output.chapters;
        let current = usize::try_from(index_at(chapters, state.position_ms)).ok();
        let sheet = if width < DESKTOP {
            width
        } else if ink.wide {
            (width * 0.36).clamp(560., 680.)
        } else {
            (width - 24.).min(520.)
        };
        let clock = |ms: i64| time(ms);
        let rows = chapters.iter().enumerate().map(|(index, chapter)| {
            let playing = Some(index) == current;
            let start = chapter.start_ms;
            let end = chapters
                .get(index + 1)
                .map_or(state.duration_ms, |next| next.start_ms);
            let name = chapter
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())
                .unwrap_or_else(|| {
                    let number = [Arg::Number(index as i32 + 1)];
                    crate::locale_format::text(cx, "compose_player_chapter_number", "Chapter %1$d", &number)
                });
            let lead = row()
                .w(px(28.))
                .flex_none()
                .justify_center()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ink.muted))
                .map(|lead| {
                    if playing {
                        lead.child(icon("icon-play", 20.).text_color(rgb(ink.accent)))
                    } else {
                        lead.child((index + 1).to_string())
                    }
                });
            let focus = ink.focus;
            div()
                .id(("chapter-choices", index))
                .role(Role::Button)
                .aria_label(name.clone())
                .aria_selected(playing)
                .tab_stop(true)
                .cursor_pointer()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .px(px(14.))
                .py(px(12.))
                .rounded(px(12.))
                .border_2()
                .border_color(if playing { rgb(ink.focus) } else { rgba(0) })
                .focus_visible(move |row| row.border_color(rgb(focus)))
                .bg(rgb(ink.card))
                .text_color(rgb(ink.text))
                .child(
                    row()
                        .gap(px(12.))
                        .child(lead)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(16.))
                                .line_height(px(20.))
                                .font_weight(FontWeight::MEDIUM)
                                .when(playing, |name| name.text_color(rgb(ink.accent)))
                                .child(name),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(14.))
                                .text_color(rgb(ink.secondary))
                                .child(clock(start)),
                        ),
                )
                .when(playing && end > start, |card| {
                    let part = ((state.position_ms - start) as f32 / (end - start) as f32).clamp(0., 1.);
                    let left = clock((end - state.position_ms).max(0));
                    card.child(
                        row()
                            .mt(px(8.))
                            .pl(px(40.))
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(4.))
                                    .rounded(px(2.))
                                    .overflow_hidden()
                                    .bg(rgba(0xffffff33))
                                    .child(div().h_full().w(relative(part)).bg(rgb(ink.accent))),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.))
                                    .text_color(rgb(ink.muted))
                                    .child(crate::locale_format::text(
                                        cx,
                                        "compose_player_chapter_remaining",
                                        "%1$s left",
                                        &[Arg::Text(&left)],
                                    )),
                            ),
                    )
                })
                .on_click(cx.listener(move |view, _, window, cx| {
                    cx.stop_propagation();
                    if view.has_playback_chapters() {
                        view.send(Command::SeekTo(start));
                        view.panel = None;
                        view.focus.focus(window, cx);
                    }
                    view.interact(cx);
                }))
        });
        let count = i32::try_from(self.output.chapters.len()).unwrap_or(i32::MAX);
        let title = crate::locale_format::text(
            cx,
            "compose_player_panel_chapters",
            "Chapters (%1$d)",
            &[Arg::Number(count)],
        );
        let close = text("compose_player_panel_close", "Close");
        div()
            .absolute()
            .right_0()
            .top_0()
            .h_full()
            .w(px(sheet))
            .occlude()
            .flex()
            .flex_col()
            .p(px(ink.size(24., 32.)))
            .when(width >= DESKTOP, |sheet| sheet.rounded_l(px(16.)))
            .bg(rgb(ink.elevated))
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(ink.size(24., 28.)))
                            .line_height(px(ink.size(32., 36.)))
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .child(caption_style::panel_button(
                        "chapters-close",
                        close,
                        close,
                        false,
                        cx,
                        |v, _| v.panel = None,
                    )),
            )
            .map(|sheet| {
                sheet.child(
                    div()
                        .id("chapter-list")
                        .mt(px(ink.size(16., 20.)))
                        .px(px(ink.size(8., 10.)))
                        .pt(px(14.))
                        .pb(px(8.))
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(rows),
                )
            })
    }
}
