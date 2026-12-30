//! The player's keys, wheel, double click and side mouse buttons, and the toast that confirms them
//! (`player-ui/controls.js`).
use super::{Command, Panel, Player, player};
use gpui::{
    Animation, AnimationExt, ClickEvent, Context, Div, KeyDownEvent, KeyUpEvent, ScrollDelta, ScrollEvent,
    SharedString, Task, Window, div, prelude::*, px, rgba,
};
use std::time::{Duration, Instant};

/// `playerToastDurationMs`.
const TOAST: Duration = Duration::from_millis(1400);
/// How long a value asked for is trusted over the one the decoder last reported.
const SETTLE: Duration = Duration::from_millis(1000);
/// A single click waits this long for a second one.
const DOUBLE_CLICK: Duration = Duration::from_millis(220);
/// Fine seeks this close together add up in the toast.
const SEEK_RUN: Duration = Duration::from_millis(800);
/// In a Watch Party only the last position of a run is sent.
const PARTY_SEEK: Duration = Duration::from_millis(300);

#[derive(Default)]
pub(crate) struct Shortcuts {
    toast: Option<Toast>,
    toasts: usize,
    space: bool,
    tap: Option<Task<()>>,
    pub(crate) seek: Option<SeekRun>,
    volume: Option<(f64, Instant)>,
    speed: Option<(f64, Instant)>,
}
struct Toast {
    text: SharedString,
    icon: Option<&'static str>,
    _hide: Task<()>,
}
pub(crate) struct SeekRun {
    forward: bool,
    total_ms: i64,
    target_ms: i64,
    at: Instant,
    _party: Option<Task<()>>,
}

/// The volume after one step of the keys or the wheel: 5 points, and only the slider goes past
/// 100 %. None when it does not change.
fn volume_step(level: f64, up: bool) -> Option<f64> {
    if up && level >= 1. {
        return None;
    }
    let points = (level * 100.).round() + if up { 5. } else { -5. };
    Some(points.clamp(0., if up { 100. } else { 200. }) / 100.)
}

/// The next speed of the panel's list, without going around its ends.
fn speed_step(speed: f64, faster: bool) -> Option<f64> {
    let at = player::SPEEDS.iter().position(|v| (v - speed).abs() < 0.0001)?;
    let next = if faster { at + 1 } else { at.checked_sub(1)? };
    player::SPEEDS.get(next).copied()
}

/// Shift with the comma (slower) or the period (faster). GPUI gives the character of the layout,
/// and most layouts have `;` and `:` there. On an English one those are another key.
fn speed_key(key: &str, layout: &str) -> Option<bool> {
    let english = [
        "0409",
        "0809",
        "0c09",
        "1009",
        "1409",
        "US",
        "ABC",
        "British",
        "Australian",
        "Canadian",
    ]
    .iter()
    .any(|id| layout.ends_with(id))
        // Linux gives the name: "English (US)".
        || layout.starts_with("English");
    match key {
        "<" => Some(false),
        ">" => Some(true),
        ";" if !english => Some(false),
        ":" if !english => Some(true),
        _ => None,
    }
}

/// Up or right is positive. A sideways wheel counts only for seeking.
fn wheel_step(delta: ScrollDelta, seeking: bool) -> Option<bool> {
    let (x, y) = match delta {
        ScrollDelta::Lines(lines) => (lines.x, lines.y),
        ScrollDelta::Pixels(pixels) => (f32::from(pixels.x), f32::from(pixels.y)),
    };
    if y != 0. && (seeking || x.abs() <= y.abs()) {
        Some(y > 0.)
    } else if seeking && x != 0. {
        Some(x < 0.)
    } else {
        None
    }
}

/// The transport's confirmation pill.
fn pill(text: SharedString, icon: Option<&'static str>, top: f32) -> Div {
    div()
        .absolute()
        .top(px(top))
        .left_0()
        .right_0()
        .flex()
        .justify_center()
        .child(
            div()
                .min_w(px(108.))
                .max_w(px(420.))
                .min_h(px(41.))
                .px(px(16.))
                .py(px(11.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(18.))
                .border_1()
                .border_color(rgba(0xffffff1f))
                .bg(rgba(0x161618e0))
                .shadow_lg()
                .text_size(px(14.))
                .line_height(px(17.5))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when_some(icon, |pill, name| pill.child(super::hud::icon(name, 18.)))
                .child(div().min_w_0().truncate().child(text)),
        )
}

impl Player {
    pub(crate) fn toast(
        &mut self,
        text: impl Into<SharedString>,
        icon: Option<&'static str>,
        cx: &mut Context<Self>,
    ) {
        // The entrance plays once: a new text on a visible toast only replaces the old one.
        if self.shortcuts.toast.is_none() {
            self.shortcuts.toasts += 1;
        }
        self.shortcuts.toast = Some(Toast {
            text: text.into(),
            icon,
            _hide: cx.spawn(async move |this, cx| {
                cx.background_executor().timer(TOAST).await;
                let _ = this.update(cx, |v, cx| {
                    v.shortcuts.toast = None;
                    cx.notify();
                });
            }),
        });
        cx.notify();
    }

    pub(crate) fn toast_layer(&self, bottom: f32, party_pill: bool) -> Option<Div> {
        let top = if party_pill { bottom + 50. } else { 20. };
        if self.hold_speed.active {
            let text = format!("{}x", self.interface.hold_speed);
            return Some(pill(text.into(), Some("icon-speed"), top));
        }
        if let Some(toast) = &self.shortcuts.toast {
            let shown = pill(toast.text.clone(), toast.icon, top).with_animation(
                ("player-toast", self.shortcuts.toasts),
                Animation::new(Duration::from_millis(260)).with_easing(gpui::ease_out_quint()),
                |pill, at| pill.opacity(at).mt(px(-12. * (1. - at))),
            );
            return Some(div().absolute().inset_0().child(shown));
        }
        self.control_notice
            .filter(|(_, when)| when.elapsed() < Duration::from_secs(4))
            .map(|(text, _)| pill(text.into(), None, top))
    }

    /// True when only the host may do it. Sending it anyway shows the reason.
    pub(crate) fn timeline_refused(&mut self, command: Command, cx: &mut Context<Self>) -> bool {
        let refused = self.party_timeline_locked();
        if refused {
            self.send(command);
            cx.notify();
        }
        refused
    }

    fn show_volume(&mut self, level: f64, icon: Option<&'static str>, cx: &mut Context<Self>) {
        let percent = (level * 100.).round() as i64;
        let text = if percent == 0 {
            crate::locale::tr(cx, "compose_player_muted", "Muted").into()
        } else {
            crate::locale_format::text(
                cx,
                "compose_player_volume_level",
                "Volume %1$s",
                &[crate::locale_format::Arg::Text(&format!("{percent}%"))],
            )
        };
        self.toast(text, icon, cx);
    }

    /// The level asked for last, or the decoder's.
    fn volume_now(&self) -> f64 {
        self.shortcuts
            .volume
            .filter(|(_, at)| at.elapsed() < SETTLE)
            .map_or(self.output.playback.volume_level, |(level, _)| level)
    }

    /// `volumeChange`: a level the user chose, kept for the next video.
    pub(crate) fn set_volume(&mut self, level: f64, cx: &mut Context<Self>) {
        self.shortcuts.volume = Some((level, Instant::now()));
        if level > 0. {
            self.restore_volume = level;
        }
        self.send(Command::Volume(level));
        self.volume.remember(level, cx);
        self.show_volume(level, None, cx);
    }

    pub(crate) fn step_volume(&mut self, up: bool, cx: &mut Context<Self>) {
        let level = self.volume_now();
        match volume_step(level, up) {
            Some(next) => self.set_volume(next, cx),
            None => self.show_volume(level, None, cx),
        }
    }

    /// `volumeChangeTemporary`: muting is not remembered.
    pub(crate) fn mute(&mut self, cx: &mut Context<Self>) {
        let level = self.volume_now();
        let next = if level > 0. {
            self.restore_volume = level;
            0.
        } else {
            self.restore_volume
        };
        self.shortcuts.volume = Some((next, Instant::now()));
        self.send(Command::Volume(next));
        let icon = if next > 0. {
            "icon-volume"
        } else {
            "icon-volume-muted"
        };
        self.show_volume(next, Some(icon), cx);
    }

    pub(crate) fn set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        if self.timeline_refused(Command::Speed(speed), cx) {
            return;
        }
        self.shortcuts.speed = Some((speed, Instant::now()));
        self.send(Command::Speed(speed));
        self.toast(format!("{speed}x"), Some("icon-speed"), cx);
    }

    fn speed_now(&self) -> f64 {
        self.shortcuts
            .speed
            .filter(|(_, at)| at.elapsed() < SETTLE)
            .map_or(f64::from(self.output.playback.speed), |(speed, _)| speed)
    }

    pub(crate) fn seek_ten(&mut self, forward: bool, cx: &mut Context<Self>) {
        let command = Command::SeekBy(if forward { 10_000 } else { -10_000 });
        if self.timeline_refused(command, cx) {
            return;
        }
        self.send(command);
        self.toast(if forward { "+10s" } else { "-10s" }, None, cx);
    }

    /// `fineSeek`: one second with the keyboard and five with the wheel.
    fn fine_seek(&mut self, forward: bool, step_ms: i64, cx: &mut Context<Self>) {
        let step = if forward { step_ms } else { -step_ms };
        if self.timeline_refused(Command::SeekBy(step), cx) {
            return;
        }
        let last = self
            .shortcuts
            .seek
            .take()
            .filter(|run| run.at.elapsed() < SEEK_RUN);
        let playback = &self.output.playback;
        let from = last.as_ref().map_or(playback.position_ms, |run| run.target_ms);
        let mut target_ms = from.saturating_add(step).max(0);
        if playback.duration_ms > 0 {
            target_ms = target_ms.min(playback.duration_ms);
        }
        let total_ms = step
            + last
                .filter(|run| run.forward == forward)
                .map_or(0, |run| run.total_ms);
        let party = self.party_synced().then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PARTY_SEEK).await;
                let _ = this.update(cx, |v, _| {
                    let run = v.shortcuts.seek.take();
                    v.send(Command::SeekTo(target_ms));
                    v.shortcuts.seek = run;
                });
            })
        });
        if party.is_none() {
            self.send(Command::SeekTo(target_ms));
        }
        self.shortcuts.seek = Some(SeekRun {
            forward,
            total_ms,
            target_ms,
            at: Instant::now(),
            _party: party,
        });
        self.toast(format!("{:+}s", total_ms / 1000), None, cx);
    }

    fn mouse_shortcuts_blocked(&self) -> bool {
        self.output.error.is_some()
            || self.panel.is_some()
            || self.playback_panel_open()
            || self.still_watching_open()
            || self.pip_locked
    }

    pub(crate) fn mouse_seek(
        &mut self,
        direction: &gpui::NavigationDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.commands.is_none()
            || self.mouse_shortcuts_blocked()
            || self.closing_pip
            || self.pip.unwrap_or(self.main_window).window_id() != window.window_handle().window_id()
            || (self.output.playback.loading && self.output.picture().is_none())
            || self.failure(cx).is_some()
        {
            return;
        }
        self.linger(cx);
        self.seek_ten(*direction == gpui::NavigationDirection::Forward, cx);
    }

    pub(crate) fn wheel(&mut self, e: &ScrollEvent, over_timeline: bool, cx: &mut Context<Self>) {
        if self.mouse_shortcuts_blocked() || e.modifiers.control || e.modifiers.platform {
            return;
        }
        let seeking = over_timeline || e.modifiers.shift;
        let Some(up) = wheel_step(e.delta, seeking) else {
            return;
        };
        self.linger(cx);
        if seeking {
            self.fine_seek(up, 5_000, cx);
        } else {
            self.step_volume(up, cx);
        }
    }

    /// One click pauses and two change fullscreen, so the first waits for the second.
    pub(crate) fn backdrop_click(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.interact(cx);
        if self.consume_hold_click() || self.pip_locked {
            self.shortcuts.tap = None;
            return;
        }
        if self.playback_panel_open() {
            self.clear_playback_panel();
        } else if self.panel.take().is_some() {
        } else if self.on_controls_ground(e.position()) {
            self.shortcuts.tap = None;
        } else if e.click_count().is_multiple_of(2) {
            self.shortcuts.tap = None;
            if self.pip.is_some() {
                self.close_pip(cx);
            } else {
                self.embedded_fullscreen(window, cx);
            }
        } else {
            self.shortcuts.tap = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DOUBLE_CLICK).await;
                let _ = this.update(cx, |v, cx| {
                    v.send(Command::Toggle);
                    cx.notify();
                });
            }));
        }
    }

    /// Another window is in front, so the key's release is not seen.
    pub(crate) fn release_space(&mut self) {
        self.shortcuts.space = false;
        self.cancel_hold_speed();
    }

    fn on_control(&self, window: &Window, cx: &Context<Self>) -> bool {
        window.focused(cx).is_some_and(|focused| focused != self.focus)
    }

    pub(crate) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mods = &event.keystroke.modifiers;
        if event.keystroke.key != "space" || !std::mem::take(&mut self.shortcuts.space) {
            return;
        }
        let boosted = self.hold_speed.active;
        self.cancel_hold_speed();
        if boosted
            || mods.control
            || mods.platform
            || mods.alt
            || self.commands.is_none()
            || self.panel.is_some()
            || self.playback_panel_open()
        {
            return;
        }
        self.linger(cx);
        self.send(Command::Toggle);
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if crate::pointer::is_hiding(event)
            || self.party_key(event, window, cx)
            || self.submission_key(event, window, cx)
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let mac_fullscreen =
            cfg!(target_os = "macos") && key == "f" && mods.control && mods.platform && !mods.alt;
        if mods.control || mods.platform || mods.alt {
            self.cancel_hold_speed();
            if mac_fullscreen && !event.is_held && !self.pip_locked {
                self.embedded_fullscreen(window, cx);
            }
            return;
        }
        let faster = speed_key(key, cx.keyboard_layout().id());
        let repeats = matches!(key, "left" | "right" | "up" | "down" | "g" | "h" | "j" | "l");
        if event.is_held && !repeats && faster.is_none() {
            return;
        }
        // Tab goes through the controls, so it needs them.
        if key == "tab" {
            self.interact(cx);
        } else {
            self.linger(cx);
        }
        match key {
            "escape" if self.pip_locked => self.pip_locked = false,
            _ if self.pip_locked => {}
            "escape" if self.still_watching_open() => self.exit_still_watching(cx),
            "enter" if self.still_watching_open() && !self.on_control(window, cx) => {
                self.play_next_episode(cx)
            }
            // Tab reaches the card's two answers, and no shortcut resumes what is about to close.
            _ if self.still_watching_open() => {}
            "escape" if self.cancel_active_auto_next() => {}
            "escape" if self.playback_panel_open() => self.clear_playback_panel(),
            "escape" if self.panel.is_some() => self.panel = None,
            "escape" if self.pip.is_some() || self.opening_pip => self.close_pip(cx),
            "escape" if window.is_fullscreen() => self.embedded_fullscreen(window, cx),
            "escape" if self.commands.is_some() || self.output.error.is_some() => self.dismiss_player(cx),
            "escape" => window.remove_window(),
            "o" if self.desktop.is_none() && self.commands.is_none() => self.pick(cx),
            "f11" | "f" => self.embedded_fullscreen(window, cx),
            _ if self.commands.is_none() || self.output.error.is_some() => {}
            // These open their own panel over another one, and close it when it is open.
            "`" => self.toggle_panel(Panel::Speed),
            "s" => self.toggle_panel(Panel::Subtitles),
            "a" => self.toggle_panel(Panel::Audio),
            "e" if self.episodes_drawer_open() => self.clear_playback_panel(),
            "e" => self.show_playback_episodes(),
            "q" if self.sources_drawer_open() => self.clear_playback_panel(),
            "q" => self.show_playback_sources(cx),
            "left" | "right" if self.playback_panel_open() => self.step_drawer_chip(key == "right", cx),
            // Tabs/Enter must reach GPUI's focusable drawer controls, not transport shortcuts.
            _ if self.playback_panel_open() => {}
            "up" | "down" if self.panel == Some(Panel::Audio) => self.send(Command::StepAudio(key == "down")),
            "up" | "down" if self.panel == Some(Panel::Speed) => {
                let at = player::SPEEDS
                    .iter()
                    .position(|v| (v - self.speed_now()).abs() < 0.0001);
                if let Some(next) =
                    at.and_then(|at| player::step_index(Some(at), player::SPEEDS.len(), key == "down"))
                {
                    self.set_speed(player::SPEEDS[next], cx)
                }
            }
            "c" if self.has_playback_chapters() => self.toggle_panel(Panel::Chapters),
            // Modal key presses must not change playback position or volume.
            _ if self.panel.is_some() => {}
            "enter" if !self.on_control(window, cx) => {
                self.skip_segment(window, cx);
            }
            "n" if mods.shift => self.play_next_episode(cx),
            "b" => self.send(Command::StepAudio(true)),
            "v" => match self.first_subtitle() {
                Some(first) => self.choose_subtitle(&first),
                None => self.send(Command::ToggleSubtitleVisibility),
            },
            "g" | "h" => self.send(Command::SubtitleDelayBy(if key == "g" { -100 } else { 100 })),
            "m" => self.mute(cx),
            "p" => self.toggle_pip(window, cx),
            "o" => self.dim_captions(false, cx),
            "i" => self.dim_captions(true, cx),
            _ if faster.is_some() => {
                if let Some(speed) = faster.and_then(|faster| speed_step(self.speed_now(), faster)) {
                    self.set_speed(speed, cx)
                }
            }
            "/" => self.set_speed(1., cx),
            // A focused control is pressed by its own key handler.
            "space" if !self.on_control(window, cx) => {
                self.shortcuts.space = true;
                self.hold_speed_key(window, cx);
            }
            "k" => self.send(Command::Toggle),
            "left" | "j" if mods.shift => self.fine_seek(false, 1_000, cx),
            "right" | "l" if mods.shift => self.fine_seek(true, 1_000, cx),
            "left" | "j" => self.seek_ten(false, cx),
            "right" | "l" => self.seek_ten(true, cx),
            "up" => self.step_volume(true, cx),
            "down" => self.step_volume(false, cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    #[test]
    fn keys_and_wheel_change_the_volume_like_the_release() {
        assert_eq!(volume_step(0.5, true), Some(0.55));
        assert_eq!(volume_step(0.98, true), Some(1.));
        assert_eq!(volume_step(1., true), None, "only the slider boosts");
        assert_eq!(volume_step(1.6, true), None);
        assert_eq!(volume_step(1.6, false), Some(1.55));
        assert_eq!(volume_step(0.03, false), Some(0.));
    }

    #[test]
    fn speed_keys_stop_at_both_ends() {
        assert_eq!(speed_step(1., true), Some(1.25));
        assert_eq!(speed_step(1., false), Some(0.75));
        assert_eq!(speed_step(2., true), None);
        assert_eq!(speed_step(0.25, false), None);
        assert_eq!(speed_step(1.1, true), None);
        assert_eq!(speed_key("<", "00000409"), Some(false));
        assert_eq!(speed_key(":", "00000409"), None);
        assert_eq!(speed_key(";", "English (US)"), None);
        assert_eq!(speed_key(";", "Dutch"), Some(false));
        assert_eq!(speed_key(":", "00000816"), Some(true));
        assert_eq!(speed_key(";", "com.apple.keylayout.Portuguese"), Some(false));
        assert_eq!(speed_key(",", "00000816"), None);
    }

    #[test]
    fn a_wheel_turn_is_one_step_and_sideways_only_seeks() {
        let lines = |x, y| ScrollDelta::Lines(point(x, y));
        assert_eq!(wheel_step(lines(0., 3.), false), Some(true));
        assert_eq!(wheel_step(lines(0., -3.), false), Some(false));
        assert_eq!(wheel_step(lines(-4., 1.), false), None);
        assert_eq!(wheel_step(lines(0., 0.), true), None);
        // Windows reports Shift and the wheel as a sideways turn, as the web view does.
        assert_eq!(wheel_step(lines(-3., 0.), true), Some(true));
        assert_eq!(wheel_step(lines(3., 0.), true), Some(false));
        assert_eq!(
            wheel_step(ScrollDelta::Pixels(point(px(0.), px(-9.))), true),
            Some(false)
        );
    }
}
