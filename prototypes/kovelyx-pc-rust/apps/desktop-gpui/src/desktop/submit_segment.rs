//! The player's Submit Timestamps panel (`submit_intro.rs`, `submitIntroModal`): tells IntroDB where the
//! intro, recap or outro of the episode on screen starts and ends.
use super::player_drawers::Drawer;
use super::*;
use gpui::{
    AnimationExt as _, Div, FontWeight, MouseButton, Role, SharedString, Stateful, div, px, rgb, rgba,
};
use nuvio_player::skip_sources::SubmitIntroRequest;

/// The kinds, as IntroDB calls them, with their names.
const KINDS: [(&str, &str, &str); 3] = [
    ("intro", "submit_intro_segment_intro", "Intro"),
    ("recap", "submit_intro_segment_recap", "Recap"),
    ("outro", "submit_intro_segment_outro", "Outro"),
];
const START: &str = "00:00";

/// What is written for an episode. It stays while the panel is closed.
#[derive(Default)]
pub(super) struct Draft {
    episode: Option<Episode>,
    kind: usize,
    status: &'static str,
    sending: bool,
}
#[derive(Clone, PartialEq)]
struct Episode {
    imdb: String,
    season: Option<i32>,
    episode: Option<i32>,
}
impl Episode {
    /// `activeSubmitIntroImdbId`: the video's IMDb id, else the title's.
    fn of(playing: &WatchProgressPlaybackSession) -> Option<Self> {
        let video = playing.video_id.split(':').next().unwrap_or_default();
        let mut ids = [video, &playing.parent_meta_id].into_iter();
        Some(Self {
            imdb: ids.find(|id| id.starts_with("tt"))?.to_owned(),
            season: playing.season_number,
            episode: playing.episode_number,
        })
    }
}

/// `MM:SS`, with the hours of a long one in the minutes.
fn clock(ms: i64) -> String {
    let seconds = ms.max(0) / 1_000;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}
/// `parseIntroTime`: minutes and seconds, or seconds alone.
fn seconds(text: &str) -> Option<f64> {
    let text = text.trim();
    let number = |text: &str| text.trim().parse::<f64>().ok().filter(|n| n.is_finite());
    let parts = text.split_once(':').or_else(|| text.split_once('.'));
    let Some((minutes, seconds)) = parts else {
        return number(text).filter(|seconds| *seconds >= 0.);
    };
    let seconds = number(seconds).filter(|seconds| (0. ..60.).contains(seconds))?;
    Some(number(minutes)? * 60. + seconds)
}

impl Player {
    /// The episode on screen, when this profile submits segments.
    fn submits_for(&self) -> Option<Episode> {
        let navigation = &self.desktop.as_ref()?.playback_navigation;
        let settings = &navigation.preferences.skip;
        let playing = navigation.segments.playing.as_ref()?;
        let submits = settings.intro_submit_enabled && !settings.intro_db_api_key.trim().is_empty();
        (submits && playing.parent_meta_type == "series")
            .then(|| Episode::of(playing))
            .flatten()
    }
    pub(crate) fn can_submit_segments(&self) -> bool {
        self.submits_for().is_some()
    }

    pub(crate) fn show_submission(&mut self, cx: &mut Context<Self>) {
        let Some(episode) = self.submits_for() else { return };
        let a = self.app();
        if a.playback_navigation.draft.episode.as_ref() != Some(&episode) {
            a.playback_navigation.draft = Draft {
                episode: Some(episode),
                ..Default::default()
            };
            reset_times(&mut a.fields);
        }
        self.open_drawer(Drawer::Submission);
        cx.notify();
    }

    /// Keys of a time that is being written. The player's own shortcuts wait.
    pub(crate) fn submission_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(a) = self.desktop.as_mut() else {
            return false;
        };
        let writing = a
            .fields
            .focus
            .filter(|field| matches!(field, Field::SegmentStart | Field::SegmentEnd));
        let open = matches!(a.playback_navigation.panel, Some(Drawer::Submission));
        let (Some(field), true) = (writing, open) else {
            return false;
        };
        let (key, mods) = (event.keystroke.key.as_str(), &event.keystroke.modifiers);
        if key == "escape" {
            self.clear_playback_panel();
            self.focus.focus(window, cx);
        } else if key == "tab" {
            return false;
        } else if !a
            .fields
            .command(field, key, mods.shift, mods.platform || mods.control, cx)
        {
            // What it types comes on through the text input.
            return true;
        }
        cx.stop_propagation();
        cx.notify();
        true
    }

    fn submit_segment(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let times = [Field::SegmentStart, Field::SegmentEnd].map(|field| seconds(a.fields.get(field)));
        let draft = &mut a.playback_navigation.draft;
        if draft.sending {
            return;
        }
        draft.status = "";
        let request = match (&draft.episode, times) {
            (
                Some(Episode {
                    imdb,
                    season: Some(season),
                    episode: Some(episode),
                }),
                [Some(from), Some(to)],
            ) if to > from => SubmitIntroRequest::new(imdb, *season, *episode, from, to, KINDS[draft.kind].0),
            _ => {
                draft.status = "Check the start and end times.";
                cx.notify();
                return;
            }
        };
        let Some(data) = a.data.clone() else { return };
        let draft = &mut a.playback_navigation.draft;
        draft.sending = true;
        let episode = draft.episode.clone();
        let work = rt().spawn(async move { data.tracking().submit_segment(&request).await });
        cx.spawn(async move |this, cx| {
            let taken = work.await.unwrap_or(false);
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let draft = &mut a.playback_navigation.draft;
                if draft.episode != episode {
                    return;
                }
                draft.sending = false;
                if taken {
                    draft.kind = 0;
                    reset_times(&mut a.fields);
                    if matches!(a.playback_navigation.panel, Some(Drawer::Submission)) {
                        v.clear_playback_panel();
                    }
                } else {
                    draft.status = "Unable to submit timestamps.";
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn submission_panel(&self, width: f32, height: f32, cx: &Context<Self>) -> Option<Div> {
        let a = self.desktop.as_ref()?;
        let draft = &a.playback_navigation.draft;
        let colors = shell::colors(a);
        let accent = rgb(colors.secondary.to_rgb_u32());
        let on_accent = rgb(colors.on_secondary.to_rgb_u32());
        let tr = |key, english| crate::locale::tr(cx, key, english);
        let label = |text: &'static str| {
            div()
                .text_size(px(11.))
                .line_height(px(13.2))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(rgba(0xffffffa3))
                .child(text)
        };
        let kinds = KINDS.iter().enumerate().map(|(i, (id, key, english))| {
            let name = tr(key, english);
            let on = draft.kind == i;
            let button = div()
                .id(*id)
                .role(Role::RadioButton)
                .aria_label(name)
                .aria_selected(on)
                .tab_index(0)
                .cursor_pointer()
                .flex_1()
                .min_w_0()
                .h(px(42.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .border_1()
                .border_color(rgba(if on { 0xffffff2e } else { 0xffffff1f }))
                .focus_visible(|s| s.border_color(rgb(0xf5f5f5)))
                .text_size(px(13.))
                .line_height(px(15.6))
                .font_weight(FontWeight::BOLD)
                .child(div().truncate().child(name))
                .on_click(cx.listener(move |v, _, _, cx| {
                    let draft = &mut v.app().playback_navigation.draft;
                    (draft.kind, draft.status) = (i, "");
                    v.interact(cx);
                }));
            if on {
                button.bg(accent).text_color(on_accent)
            } else {
                button
                    .bg(rgba(0xffffff14))
                    .text_color(rgba(0xffffffb8))
                    .hover(|s| s.bg(rgba(0xffffff21)))
            }
        });
        let time = |field: Field, id, title: &'static str, capture_id| {
            let input = super::text_field::input(field, id, START, a, cx)
                .max_w_full()
                .h(px(46.))
                .px(px(12.))
                .py(px(0.))
                .flex()
                .items_center()
                .rounded(px(12.))
                .border_color(rgba(0xffffff1f))
                .bg(rgba(0xffffff14))
                .text_size(px(16.))
                .line_height(px(20.))
                .aria_label(title);
            let capture = tr("submit_intro_capture_button", "Capture");
            let capture = button(capture_id, capture, a, cx, move |v, cx| {
                let now = v.scrub_ms.unwrap_or(v.output.playback.position_ms);
                let a = v.app();
                *a.fields.get_mut(field) = clock(now);
                a.playback_navigation.draft.status = "";
                cx.notify();
            });
            let text = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(label(title))
                .child(input);
            div().flex().items_end().gap(px(10.)).child(text).child(capture)
        };
        let submit = tr("submit_intro_button_submit", "Submit");
        let submit = if draft.sending {
            SharedString::from(format!("{submit}..."))
        } else {
            submit.into()
        };
        let close = |v: &mut Player, cx: &mut Context<Player>| {
            v.clear_playback_panel();
            cx.notify();
        };
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .pt(px(18.))
            .px(px(20.))
            .pb(px(14.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(18.))
                    .line_height(px(22.5))
                    .font_weight(FontWeight::BOLD)
                    .child(tr("submit_intro_title", "Submit Timestamps")),
            )
            .child(button(
                "submission-close",
                tr("action_close", "Close"),
                a,
                cx,
                close,
            ));
        let types = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(label(tr("submit_intro_segment_type_label", "SEGMENT TYPE")))
            .child(div().flex().gap(px(8.)).children(kinds));
        let answers = div()
            .flex()
            .gap(px(10.))
            .child(
                button("submission-cancel", tr("action_cancel", "Cancel"), a, cx, close)
                    .flex_1()
                    .justify_center(),
            )
            .child(
                button("submission-send", submit, a, cx, |v, cx| v.submit_segment(cx))
                    .flex_grow(2.)
                    .flex_basis(px(0.))
                    .justify_center()
                    .bg(accent)
                    .text_color(on_accent)
                    .border_color(rgba(0xffffff2e))
                    .when(draft.sending, |s| s.opacity(0.6)),
            );
        let form = div()
            .id("submission-form")
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(20.))
            .pb(px(20.))
            .child(types)
            .child(time(
                Field::SegmentStart,
                "segment-start",
                tr("submit_intro_start_time_label", "START TIME (MM:SS)"),
                "capture-start",
            ))
            .child(time(
                Field::SegmentEnd,
                "segment-end",
                tr("submit_intro_end_time_label", "END TIME (MM:SS)"),
                "capture-end",
            ))
            .child(
                div()
                    .min_h(px(18.))
                    .text_size(px(12.))
                    .line_height(px(16.2))
                    .text_color(rgb(0xffb4b4))
                    .child(draft.status),
            )
            .child(answers);
        let panel = div()
            .id("submission")
            .role(Role::Dialog)
            .occlude()
            .relative()
            .w(px((width * 0.92).min(520.)))
            .max_h(px((height * 0.9).min(600.)))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(24.))
            .border_1()
            .border_color(rgba(0xffffff1f))
            .bg(dialog::surface(a))
            .text_color(rgb(0xffffff))
            .shadow_lg()
            .child(header)
            .child(form);
        let panel = if cx.reduce_motion() {
            panel.into_any_element()
        } else {
            let slide = gpui::Animation::new(Duration::from_millis(260)).with_easing(gpui::ease_out_quint());
            panel
                .with_animation("submission-in", slide, |panel, shown| {
                    panel.opacity(shown).top(px(14. * (1. - shown)))
                })
                .into_any_element()
        };
        let backdrop = div()
            .id("submission-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(MouseButton::Left, cx.listener(move |v, _, _, cx| close(v, cx)));
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x0000008a))
                .child(backdrop)
                .child(panel),
        )
    }
}

fn reset_times(fields: &mut Fields) {
    for field in [Field::SegmentStart, Field::SegmentEnd] {
        *fields.get_mut(field) = START.into();
    }
}

/// `.panel-button` and `.capture-button`.
fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    a: &Desktop,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tab_index(0)
        .cursor_pointer()
        .flex_none()
        .min_h(px(40.))
        .px(px(16.))
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_1()
        .border_color(rgba(0xffffff1f))
        .focus_visible(|s| s.border_color(rgb(0xf5f5f5)))
        .bg(rgb(shell::colors(a).background_card.to_rgb_u32()))
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .text_size(px(14.))
        .line_height(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            run(v, cx);
            v.interact(cx);
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_and_written_like_the_release() {
        assert_eq!(clock(83_900), "01:23");
        assert_eq!(clock(-1), "00:00");
        assert_eq!(clock(3_723_000), "62:03");
        assert_eq!(seconds("01:23"), Some(83.));
        assert_eq!(seconds("1.05"), Some(65.));
        assert_eq!(seconds(" 90 "), Some(90.));
        for wrong in ["", "1:75", "a:10", "1:2:3", "-5"] {
            assert_eq!(seconds(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_episode_is_known_by_its_imdb_id() {
        let mut playing = WatchProgressPlaybackSession {
            video_id: "tt0000001:1:2".into(),
            parent_meta_id: "tmdb:7".into(),
            ..Default::default()
        };
        assert_eq!(Episode::of(&playing).unwrap().imdb, "tt0000001");
        playing.video_id = "kitsu:1:2".into();
        assert!(Episode::of(&playing).is_none());
        playing.parent_meta_id = "tt0000002".into();
        assert_eq!(Episode::of(&playing).unwrap().imdb, "tt0000002");
    }
}
