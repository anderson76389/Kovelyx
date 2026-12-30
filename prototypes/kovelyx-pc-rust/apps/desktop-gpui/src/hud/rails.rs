//! `player-rail-modal`: speed, audio and subtitles at the left, over what still shows below them.
use super::{
    ink::{Ink, alpha},
    *,
};
use nuvio_gpui_tracking::{SubtitleOption, SubtitlePanel};
use nuvio_player::subtitle_selection::OFF_LANGUAGE_KEY;
use std::sync::Arc;

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
type Marked = std::collections::BTreeMap<(&'static str, usize), (String, gpui::Bounds<gpui::Pixels>)>;
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    static ROWS: std::cell::RefCell<Marked> = const { std::cell::RefCell::new(Marked::new()) };
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(crate) fn track_fixture_bounds(list: &'static str, index: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
    ROWS.with_borrow_mut(|rows| rows.remove(&(list, index)))
        .map(|(_, bounds)| bounds)
}
#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl Player {
    pub(crate) fn subtitle_picker_bounds(
        clear: bool,
    ) -> std::collections::BTreeMap<(String, String), gpui::Bounds<gpui::Pixels>> {
        ROWS.with_borrow_mut(|rows| {
            let shown = rows
                .iter()
                .filter(|((list, _), _)| matches!(*list, "Languages" | "Subtitles"))
                .map(|((list, _), (label, bounds))| (((*list).to_owned(), label.clone()), *bounds))
                .collect();
            if clear {
                rows.clear();
            }
            shown
        })
    }
}

/// Where a row is, for the fixtures that press it.
fn marked(row: Stateful<Div>, _list: &'static str, _index: usize, _label: &str) -> Stateful<Div> {
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let row = {
        let label = _label.to_owned();
        let mark = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                ROWS.with_borrow_mut(|rows| rows.insert((_list, _index), (label.clone(), bounds)));
            },
        );
        row.relative().child(mark.absolute().inset_0())
    };
    row
}

/// `.track-row`, with the mark of the chosen one at its end.
fn track_row(
    list: &'static str,
    index: usize,
    label: &str,
    selected: bool,
    cx: &Context<Player>,
    choose: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Stateful<Div> {
    let ink = Ink::of(cx);
    let (strong, focus) = (ink.strong, ink.focus);
    let row = row()
        .id((list, index))
        .role(Role::Button)
        .tab_stop(true)
        .aria_label(label.to_owned())
        .aria_selected(selected)
        .w_full()
        .flex_none()
        .cursor_pointer()
        .justify_between()
        .gap(px(12.))
        .min_h(px(ink.size(42., 50.)))
        .px(px(ink.size(10., 14.)))
        .py(px(ink.size(8., 11.)))
        .rounded(px(ink.size(12., 14.)))
        .border_1()
        .border_color(rgba(0))
        .focus_visible(move |row| row.border_color(rgb(focus)))
        .text_color(rgba(0xffffffeb))
        .when(selected, |row| {
            row.bg(rgb(ink.accent))
                .text_color(rgb(ink.on_accent))
                .font_weight(FontWeight::BOLD)
                .hover(move |row| row.bg(rgb(strong)))
        })
        .when(!selected, |row| row.hover(|row| row.bg(rgba(0xffffff14))))
        .on_click(cx.listener(move |v, _, _, cx| {
            cx.stop_propagation();
            choose(v, cx);
            v.interact(cx);
        }));
    marked(row, list, index, label)
}

/// `.track-check` takes its place in every row.
fn check(selected: bool, cx: &Context<Player>) -> gpui::Svg {
    let ink = Ink::of(cx);
    icon("icon-check", ink.size(18., 21.))
        .text_color(rgb(ink.on_accent))
        .when(!selected, |mark| mark.invisible())
}

/// `.track-label`.
fn label(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(15.))
        .line_height(px(18.75))
        .child(text.into())
}

/// `.track-empty`.
fn empty(text: &'static str) -> Div {
    div()
        .px(px(12.))
        .pt(px(36.))
        .pb(px(44.))
        .text_center()
        .text_size(px(14.))
        .line_height(px(18.9))
        .text_color(rgba(0xffffffa3))
        .child(text)
}

fn track_list(id: &'static str, height: f32, audio: bool, cx: &Context<Player>) -> Stateful<Div> {
    let ink = Ink::of(cx);
    div()
        .id(id)
        .occlude()
        .max_h(px(height))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(if audio {
            ink.size(6., 8.)
        } else {
            ink.size(4., 7.)
        }))
        .pt(px(ink.size(8., 10.)))
        .pb(px(8.))
}

/// Widths of a grid's columns: a least width and a share of what is there each.
fn columns<const N: usize>(free: f32, wanted: [(f32, f32); N]) -> [f32; N] {
    let mut fixed = [false; N];
    loop {
        let taken: f32 = (0..N).filter(|n| fixed[*n]).map(|n| wanted[n].0).sum();
        let shares: f32 = (0..N).filter(|n| !fixed[*n]).map(|n| wanted[n].1).sum();
        let unit = (free - taken).max(0.) / shares.max(f32::EPSILON);
        let short = (0..N)
            .filter(|n| !fixed[*n])
            .find(|n| wanted[*n].1 * unit < wanted[*n].0);
        match short {
            Some(n) => fixed[n] = true,
            None => {
                return std::array::from_fn(|n| {
                    if fixed[n] {
                        wanted[n].0
                    } else {
                        wanted[n].1 * unit
                    }
                });
            }
        }
    }
}

/// What the subtitle panel shows: the language that was opened, and the row that was pressed until
/// the player has it.
#[derive(Default)]
pub(crate) struct Opened {
    language: Option<String>,
    pressed: Option<String>,
}

impl Opened {
    /// `resetSubtitleSelectionState`.
    pub(crate) fn of(panel: &SubtitlePanel) -> Self {
        Self {
            language: None,
            pressed: panel
                .options
                .iter()
                .find(|option| option.is_selected)
                .map(|option| option.id.clone()),
        }
    }

    /// The language on show, one that is there.
    fn language<'a>(&'a self, panel: &'a SubtitlePanel) -> &'a str {
        let known = |key: &str| panel.languages.iter().any(|language| language.key == key);
        let chosen = panel.languages.iter().find(|language| language.is_selected);
        self.language
            .as_deref()
            .filter(|key| known(key))
            .or_else(|| chosen.map(|language| language.key.as_str()))
            .unwrap_or(OFF_LANGUAGE_KEY)
    }

    fn marks(&self, option: &SubtitleOption, language: &str, panel: &SubtitlePanel) -> bool {
        // A row pressed in another language says nothing about this one.
        let pressed = self.pressed.as_ref().filter(|id| {
            panel
                .options
                .iter()
                .any(|option| option.id == **id && option.language_key == language)
        });
        pressed.map_or(option.is_selected, |id| *id == option.id)
    }
}

struct Room {
    left: f32,
    top: f32,
    bottom: f32,
    heading: f32,
    /// For the content under the title.
    height: f32,
}

fn room(width: f32, height: f32, status: bool, ink: &Ink) -> Room {
    let (narrow, short) = (width < DESKTOP, height <= 680.);
    let side = (width * 0.04).clamp(28., 52.);
    let left = if narrow { 24. } else { side };
    let top = match (short, narrow) {
        (true, _) => 24.,
        (_, true) => 28.,
        _ => side,
    };
    // `--rail-bottom-clearance`: the bar at the bottom stays in sight.
    let clearance = metrics(width).bottom + 90.;
    let mut bottom = if short || narrow {
        clearance
    } else {
        clearance.max((height * 0.11).clamp(64., 124.))
    };
    if status && !short {
        bottom = bottom.max(144.);
    }
    let heading = if short { 38. } else { ink.size(46., 62.) };
    Room {
        left,
        top,
        bottom,
        heading,
        height: (height - top - bottom - heading).max(64.),
    }
}

impl Player {
    pub(super) fn rails(
        &self,
        overlay: Stateful<Div>,
        panel: Panel,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ink = Ink::of(cx);
        let subtitles = (panel == Panel::Subtitles).then(|| self.subtitle_panel());
        let sync = subtitles
            .as_ref()
            .map(|panel| panel.sync.clone())
            .filter(|sync| !sync.is_empty());
        let room = room(width, height, sync.is_some(), ink);
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let title = match panel {
            Panel::Audio => text("compose_player_audio_tracks", "Audio Tracks"),
            Panel::Subtitles => text("compose_player_subtitles", "Subtitles"),
            _ => text("compose_player_speed", "Playback speed"),
        };
        let (size, line) = match (height <= 680., ink.wide) {
            (true, _) => (24., 30.),
            (_, true) => (34., 42.),
            _ => (28., 34.),
        };
        let sheet = div().absolute().left(px(room.left)).child(
            div()
                .h(px(room.heading))
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(size))
                .line_height(px(line))
                .child(title),
        );
        let Some(subtitles) = subtitles else {
            let widest = if ink.wide {
                width - (width * 0.12).clamp(112., 224.)
            } else {
                width - 2. * room.left
            };
            let list = track_list("tracks", room.height, true, cx);
            let list = if panel == Panel::Audio {
                self.audio_rows(list, cx)
            } else {
                self.speed_rows(list, cx)
            };
            return overlay.child(
                sheet
                    .bottom(px(room.bottom))
                    .w(px(ink.size(444., 560.).min(widest)))
                    .child(list),
            );
        };
        overlay
            .child(
                sheet
                    .top(px(room.top))
                    .child(self.subtitle_rails(&subtitles, width, room.height, cx)),
            )
            .children(sync.map(|sync| sync_status(&sync, room.left.max(28.), cx)))
    }

    fn speed_rows(&self, list: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let now = self.output.playback.speed;
        list.children(crate::player::SPEEDS.iter().enumerate().map(|(index, &speed)| {
            let selected = (f64::from(now) - speed).abs() < 0.05;
            let name = format!("{speed}x");
            audio_row(
                track_row("tracks", index, &name, selected, cx, move |v, cx| {
                    v.set_speed(speed, cx);
                    v.panel = None;
                }),
                Ink::of(cx),
            )
            .child(label(name))
            .child(check(selected, cx))
        }))
    }

    fn audio_rows(&self, list: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        let ink = Ink::of(cx);
        let tracks = &self.output.playback.audio_tracks;
        if tracks.is_empty() {
            let none = crate::locale::tr(
                cx,
                "compose_player_no_audio_tracks_available",
                "No audio tracks available",
            );
            return list.child(empty(none));
        }
        list.children(tracks.iter().enumerate().filter_map(|(index, track)| {
            let id: i32 = track.id.parse().ok()?;
            let language = Some(track.language.trim())
                .filter(|code| !code.is_empty() && !code.eq_ignore_ascii_case("und"))
                .map(|code| {
                    nuvio_core::languages::language_label(code)
                        .map_or_else(|| code.to_uppercase(), str::to_owned)
                });
            let name = Some(track.label.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
                .or_else(|| language.clone())
                .unwrap_or_else(|| {
                    let number = [crate::locale_format::Arg::Number(index as i32 + 1)];
                    crate::locale_format::text(cx, "compose_player_track_number", "Track %1$d", &number)
                });
            let copy = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(ink.size(16., 18.)))
                        .line_height(px(ink.size(24., 26.)))
                        .child(name.clone()),
                )
                .children(language.map(|language| metadata(language, track.selected, ink)));
            Some(
                audio_row(
                    track_row("tracks", index, &name, track.selected, cx, move |v, _| {
                        v.send(Command::Audio(id));
                        v.panel = None;
                    }),
                    ink,
                )
                .child(copy)
                .child(check(track.selected, cx)),
            )
        }))
    }

    fn subtitle_rails(
        &self,
        panel: &Arc<SubtitlePanel>,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ink = Ink::of(cx);
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let language = self.subtitles_opened.language(panel);
        let options: Vec<_> = panel
            .options
            .iter()
            .filter(|option| option.language_key == language)
            .collect();
        let marked = |option: &SubtitleOption| self.subtitles_opened.marks(option, language, panel);
        let title_line = ink.size(20., 22.);
        let gap = ink.size(8., 12.);
        let inner = (height - title_line - gap).max(42.);
        let styled = language != OFF_LANGUAGE_KEY && options.iter().any(|option| marked(option));
        let style = styled.then(|| self.caption_style(inner, cx)).flatten();
        let widest = width - (width * 0.08).clamp(56., 104.);
        let (space, sides) = if ink.wide {
            const GAP: f32 = 28.;
            let sheet = (width - (width * 0.12).clamp(112., 224.)).min(1_280.);
            if style.is_some() {
                let wanted = [(250., 0.78), (400., 1.25), (340., 1.)];
                (GAP, columns(sheet - 2. * GAP, wanted))
            } else {
                let [languages, options] = columns(sheet.min(860.) - GAP, [(250., 0.8), (400., 1.2)]);
                (GAP, [languages, options, 0.])
            }
        } else if width < DESKTOP {
            (14., [180., 260., 260.])
        } else {
            (14., [200., 300., 280.])
        };
        let rail = |key, fallback, side: f32| {
            div().flex_none().w(px(side)).flex().flex_col().gap(px(gap)).child(
                div()
                    .flex_none()
                    .truncate()
                    .text_size(px(ink.size(14., 16.)))
                    .line_height(px(title_line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ink.muted))
                    .child(text(key, fallback)),
            )
        };
        let languages = track_list("Languages", inner, false, cx).children(
            panel
                .languages
                .iter()
                .enumerate()
                .map(|(index, item)| self.language_row(index, item, item.key == language, cx)),
        );
        let list = track_list("Subtitles", inner, false, cx);
        let list = if language == OFF_LANGUAGE_KEY {
            list.child(empty(text("compose_player_none", "None")))
        } else if !options.is_empty() {
            list.children(
                options
                    .iter()
                    .enumerate()
                    .map(|(index, option)| subtitle_row(index, option, marked(option), cx)),
            )
        } else if panel.is_loading_addon_subtitles {
            list.child(empty(text("streams_loading_subtitles", "Loading subtitles…")))
        } else {
            list.child(empty(text(
                "compose_player_no_subtitles_found",
                "No subtitles found",
            )))
        };
        div()
            .id("subtitle-rails")
            .flex()
            .items_start()
            .gap(px(space))
            .max_w(px(if ink.wide { width } else { widest }))
            .overflow_x_scroll()
            .child(rail("compose_player_languages", "Languages", sides[0]).child(languages))
            .child(
                rail("compose_player_subtitles", "Subtitles", sides[1])
                    .child(list)
                    // Without a subtitle there is no style column to hold it.
                    .when(style.is_none(), |rail| rail.children(self.local_sync_button(cx))),
            )
            .children(style.map(|style| rail("compose_player_style", "Style", sides[2]).child(style)))
    }

    fn language_row(
        &self,
        index: usize,
        item: &nuvio_gpui_tracking::SubtitleLanguage,
        selected: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let ink = Ink::of(cx);
        let key = item.key.clone();
        track_row("Languages", index, &item.label, selected, cx, move |v, _| {
            v.subtitles_opened.language = Some(key.clone());
            v.show_captions();
            if key == OFF_LANGUAGE_KEY {
                v.subtitles_opened.pressed = None;
                v.send(Command::Subtitle(-1));
            }
        })
        .child(label(item.label.clone()))
        .when(item.count > 0, |row| {
            row.child(
                div()
                    .flex_none()
                    .ml(px(ink.size(6., 10.)))
                    .px(px(ink.size(8., 9.)))
                    .py(px(ink.size(3., 4.)))
                    .rounded_full()
                    .bg(if selected {
                        rgba(0xffffff2e)
                    } else {
                        alpha(ink.accent, 0.85)
                    })
                    .text_color(rgb(ink.on_accent))
                    .text_size(px(ink.size(11., 12.)))
                    .line_height(px(ink.size(14., 15.)))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(item.count.to_string()),
            )
        })
    }

    /// A subtitle that `V` hid is on screen again with whatever is chosen next.
    fn show_captions(&mut self) {
        let on = self
            .output
            .playback
            .subtitle_tracks
            .iter()
            .any(|track| track.selected);
        if self.output.subtitles_hidden && on {
            self.send(Command::ToggleSubtitleVisibility);
        }
    }

    /// Whether there are lines to read, those around where the user pressed, and what is said
    /// when there are none.
    fn caption_lines(&self, cx: &Context<Self>) -> (bool, Vec<Line>, Option<&'static str>) {
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let nothing = || text("compose_player_no_subtitle_lines_found", "No subtitle lines found");
        let Some(panel) = &self.output.subtitles else {
            // A player without a profile reads the lines itself.
            let tracks = &self.output.playback.subtitle_tracks;
            let there =
                !self.output.subtitles_hidden && tracks.iter().any(|track| track.selected && track.external);
            let captured = self.output.subtitle_cue_capture.as_ref().filter(|_| there);
            let lines: Vec<Line> = captured
                .iter()
                .flat_map(|capture| &capture.cues)
                .map(|cue| (cue.index, cue.time_label.clone(), cue.text.clone()))
                .collect();
            let none = (captured.is_some() && lines.is_empty()).then(nothing);
            return (there, lines, none);
        };
        let there = panel.has_selected_addon_subtitle;
        let says = if !there {
            Some(text(
                "compose_player_select_addon_subtitle_first",
                "Select an addon subtitle first",
            ))
        } else if panel.reading_lines {
            Some(text("compose_player_loading_lines", "Loading subtitle lines..."))
        } else if panel.lines_error.starts_with("Could not") {
            Some(text(
                "compose_player_subtitle_lines_load_error",
                "Unable to load subtitle lines",
            ))
        } else {
            let none = !panel.lines_error.is_empty() || (panel.captured_ms.is_some() && panel.cues.is_empty());
            none.then(nothing)
        };
        let lines = panel
            .cues
            .iter()
            .filter(|_| there)
            .map(|cue| (cue.index, cue.time_label.clone(), cue.text.clone()))
            .collect();
        (there, lines, says)
    }

    /// The line spoken now sets the delay of an external subtitle.
    pub(super) fn caption_sync_section(&self, cx: &Context<Self>) -> Div {
        let ink = Ink::of(cx);
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let (there, lines, says) = self.caption_lines(cx);
        let capture = self
            .output
            .subtitle_cue_capture
            .as_ref()
            .map_or(0, |capture| capture.id);
        let button = |id, key, fallback, command: Command| {
            let name = text(key, fallback);
            caption_style::panel_button(id, name, name, false, cx, move |v, _| {
                if there {
                    v.send(command)
                }
            })
            // Nothing to read the lines of.
            .when(!there, |button| button.opacity(0.45).cursor_default())
        };
        let focus = ink.focus;
        let rows = lines.into_iter().map(|(index, time, line)| {
            let row = div()
                .id(("caption-captured-cues", index))
                .role(Role::Button)
                .aria_label(format!("{time} {line}"))
                .tab_stop(true)
                .cursor_pointer()
                .w_full()
                .flex()
                .items_start()
                .gap(px(8.))
                .p(px(8.))
                .rounded(px(8.))
                .border_1()
                .border_color(rgba(0))
                .focus_visible(move |row| row.border_color(rgb(focus)))
                .bg(rgba(0xffffff14))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(ink.focus))
                        .text_size(px(11.))
                        .line_height(px(13.75))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .child(time),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_color(rgba(0xffffffd1))
                        .text_size(px(12.))
                        .line_height(px(15.6))
                        .line_clamp(2)
                        .child(line.replace('\n', " ")),
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    cx.stop_propagation();
                    v.send(Command::ApplySubtitleCue(capture, index));
                    v.interact(cx);
                }));
            marked(row, "caption-captured-cues", index, &line)
        });
        caption_style::section(text("compose_player_auto_sync", "Auto Sync"), cx)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(ink.size(8., 10.)))
                    .when(self.output.subtitles.is_some(), |row| {
                        row.child(button(
                            "caption-reload-cues",
                            "compose_player_reload",
                            "Reload",
                            Command::ReloadSubtitleCues,
                        ))
                    })
                    .child(button(
                        "caption-capture-cue",
                        "compose_player_capture_line",
                        "Capture",
                        Command::CaptureSubtitleCue,
                    )),
            )
            .children(says.map(|says| {
                div()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(rgb(ink.muted))
                    .child(says)
            }))
            .children(rows)
            .children(self.local_sync_button(cx))
    }
}

/// Its place, when it is said, and what.
type Line = (usize, String, String);

/// `.audio-rail-panel .track-row`.
fn audio_row(row: Stateful<Div>, ink: &Ink) -> Stateful<Div> {
    row.px(px(ink.size(12., 16.)))
        .py(px(ink.size(8., 13.)))
        .min_h(px(ink.size(42., 58.)))
}

/// `.subtitle-option-metadata`.
fn metadata(text: impl Into<gpui::SharedString>, selected: bool, ink: &Ink) -> Div {
    div()
        .truncate()
        .text_size(px(ink.size(12., 14.)))
        .line_height(px(ink.size(16., 19.)))
        .text_color(if selected {
            alpha(ink.on_accent, 0.82)
        } else {
            rgb(ink.muted)
        })
        .child(text.into())
}

fn subtitle_row(index: usize, option: &SubtitleOption, selected: bool, cx: &Context<Player>) -> Stateful<Div> {
    let ink = Ink::of(cx);
    let quiet = alpha(ink.on_accent, 0.9);
    let chip = || {
        div()
            .flex_none()
            .rounded_full()
            .px(px(8.))
            .py(px(3.))
            .text_size(px(11.))
            .line_height(px(14.))
            .bg(rgba(0xffffff14))
            .text_color(rgba(0xffffffc7))
    };
    let on = |chip: Div| {
        chip.when(selected, |chip| {
            chip.bg(alpha(ink.on_accent, 0.14)).text_color(quiet)
        })
    };
    let source = chip()
        .flex_shrink_1()
        .min_w_0()
        .truncate()
        .px(px(ink.size(8., 10.)))
        .py(px(ink.size(3., 4.)))
        .text_size(px(ink.size(11., 12.)))
        .line_height(px(ink.size(14., 15.)))
        .when(selected, |chip| {
            chip.border_1()
                .border_color(rgba(0xffffff38))
                .bg(rgba(0xffffff24))
                .text_color(quiet)
        })
        .child(option.source_label.clone());
    let synced = option.is_auto_synced.then(|| {
        let tint = if selected { quiet } else { rgba(0xffffffc7) };
        on(chip())
            .flex()
            .items_center()
            .gap(px(4.))
            .line_height(px(13.2))
            .child(icon("icon-sync", 12.).text_color(tint))
            .child(crate::locale::tr(cx, "autosync_label_synced", "Auto synced"))
    });
    let title = row()
        .min_w_0()
        .gap(px(6.))
        .child(
            div()
                .min_w_0()
                .text_size(px(ink.size(16., 18.)))
                .line_height(px(ink.size(24., 26.)))
                .line_clamp(2)
                .child(option.title.clone()),
        )
        .when(!option.format_badge.is_empty(), |line| {
            line.child(on(chip()).child(option.format_badge.clone()))
        });
    let chosen = option.clone();
    track_row("Subtitles", index, &option.title, selected, cx, move |v, _| {
        v.subtitles_opened.pressed = Some(chosen.id.clone());
        v.show_captions();
        v.choose_subtitle(&chosen);
    })
    .px(px(ink.size(12., 16.)))
    .py(px(ink.size(9., 12.)))
    .min_h(px(ink.size(0., 82.)))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(ink.size(6., 8.)))
            .child(row().min_w_0().gap(px(6.)).child(source).children(synced))
            .child(title)
            .when(!option.metadata.is_empty(), |copy| {
                copy.child(metadata(option.metadata.clone(), selected, ink))
            }),
    )
    .child(check(selected, cx))
}

/// `.subtitle-sync-status`: what an alignment is doing, or what came of it.
fn sync_status(state: &str, left: f32, cx: &Context<Player>) -> Div {
    let ink = Ink::of(cx);
    let (glyph, color, key, fallback) = match state {
        "synced" => ("icon-check", 0x4caf50, "autosync_status_synced", "Synced"),
        "in_progress" => (
            "icon-sync",
            0xffb300,
            "autosync_status_in_progress",
            "In progress",
        ),
        "no_fit" => (
            "icon-sync-status-priority",
            0xab47bc,
            "autosync_status_no_fit",
            "No fit",
        ),
        "failed" => (
            "icon-sync-status-close",
            0xef5350,
            "autosync_status_failed",
            "Failed",
        ),
        "not_needed" => (
            "icon-sync-status-arrow",
            ink.secondary,
            "autosync_status_not_needed",
            "Not needed",
        ),
        _ => (
            "icon-sync-status-minus",
            ink.secondary,
            "autosync_status_no_reference",
            "No reference",
        ),
    };
    let glyph = icon(glyph, 20.).text_color(rgb(color));
    let glyph = if state == "in_progress" && !cx.reduce_motion() {
        glyph
            .with_animation(
                "subtitle-sync",
                gpui::Animation::new(Duration::from_millis(1_200)).repeat(),
                |glyph, turn| glyph.with_transformation(gpui::Transformation::rotate(gpui::percentage(turn))),
            )
            .into_any_element()
    } else {
        glyph.into_any_element()
    };
    row()
        .absolute()
        .left(px(left))
        .bottom(px(72.))
        .gap(px(12.))
        .child(
            row()
                .flex_none()
                .justify_center()
                .size(px(32.))
                .rounded_full()
                .bg(alpha(color, 0.18))
                .child(glyph),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(18.))
                        .line_height(px(24.))
                        .text_color(rgb(ink.muted))
                        .child(crate::locale::tr(cx, "autosync_status_title", "Auto Sync Status")),
                )
                .child(
                    div()
                        .text_size(px(22.))
                        .line_height(px(28.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(color))
                        .child(crate::locale::tr(cx, key, fallback)),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_share_what_the_least_widths_leave() {
        let [languages, options, style] = columns(1_000., [(250., 0.78), (400., 1.25), (340., 1.)]);
        assert_eq!(style, 340.);
        assert!((languages + options - 660.).abs() < 0.01 && languages >= 250. && options >= 400.);
        let [languages, options] = columns(832., [(250., 0.8), (400., 1.2)]);
        assert!((languages - 332.8).abs() < 0.01 && (options - 499.2).abs() < 0.01);
        assert_eq!(columns(100., [(250., 0.8), (400., 1.2)]), [250., 400.]);
    }

    #[test]
    fn a_pressed_row_is_marked_until_another_language_is_opened() {
        let option = |id: &str, language: &str, is_selected| SubtitleOption {
            id: id.into(),
            language_key: language.into(),
            is_selected,
            ..Default::default()
        };
        let language = |key: &str, is_selected| nuvio_gpui_tracking::SubtitleLanguage {
            key: key.into(),
            is_selected,
            ..Default::default()
        };
        let panel = SubtitlePanel {
            languages: vec![
                language(OFF_LANGUAGE_KEY, false),
                language("en", true),
                language("pt", false),
            ],
            options: vec![
                option("a", "en", true),
                option("b", "en", false),
                option("c", "pt", false),
            ],
            ..Default::default()
        };
        let mut opened = Opened::of(&panel);
        assert_eq!(opened.language(&panel), "en");
        assert!(opened.marks(&panel.options[0], "en", &panel));
        opened.pressed = Some("b".into());
        assert!(!opened.marks(&panel.options[0], "en", &panel));
        assert!(opened.marks(&panel.options[1], "en", &panel));
        opened.language = Some("pt".into());
        assert!(!opened.marks(&panel.options[2], "pt", &panel));
        opened.language = Some("gone".into());
        assert_eq!(opened.language(&panel), "en");
    }
}
