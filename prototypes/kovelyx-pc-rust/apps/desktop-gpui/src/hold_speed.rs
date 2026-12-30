//! An ordinary primary-button long press on the actual video backdrop.
use super::{Player, player::Command};
use gpui::{Context, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Task, Window, px};
use std::time::Duration;

const HOLD: Duration = Duration::from_millis(220);

#[derive(Default)]
pub(crate) struct HoldSpeed {
    origin: Option<Point<Pixels>>,
    /// Started with the space bar: the pointer does not end it.
    keyboard: bool,
    timer: Option<Task<()>>,
    pub(crate) active: bool,
    /// It only plays while it is held (`pausedBeforeSpeedBoosting`).
    paused: bool,
    swallow_click: bool,
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl HoldSpeed {
    pub(crate) fn armed(&self) -> bool {
        self.origin.is_some() && self.timer.is_some()
    }
}

impl Player {
    fn can_hold_speed(&self, window: &Window) -> bool {
        let playback = &self.output.playback;
        self.interface.hold_speed_enabled
            && self.commands.is_some()
            && self.output.picture().is_some()
            && self.output.error.is_none()
            && !playback.loading
            && !playback.ended
            && self.main_window.window_id() == window.window_handle().window_id()
            && window.is_window_active()
            && self.pip.is_none()
            && !self.opening_pip
            && !self.party_synced()
            && self.panel.is_none()
            && !self.playback_panel_open()
            && !self.still_watching_open()
            && self.volume_drag.is_none()
            && self.scrub_ms.is_none()
    }

    pub(crate) fn hold_speed_press(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel_hold_speed();
        self.hold_speed.swallow_click = false;
        if !self.can_hold_speed(window)
            || self.on_controls_ground(e.position)
            || e.click_count != 1
            || e.modifiers.alt
            || e.modifiers.control
            || e.modifiers.platform
            || e.modifiers.shift
        {
            return;
        }
        self.arm_hold_speed(e.position, false, window, cx);
    }

    /// Holding the space bar does the same as holding the button.
    pub(crate) fn hold_speed_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_hold_speed();
        if self.can_hold_speed(window) {
            self.arm_hold_speed(Point::default(), true, window, cx);
        }
    }

    fn arm_hold_speed(
        &mut self,
        origin: Point<Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = f64::from(self.interface.hold_speed);
        if (f64::from(self.output.playback.speed) - target).abs() < 0.0001 {
            return;
        }
        self.hold_speed.origin = Some(origin);
        self.hold_speed.keyboard = keyboard;
        self.hold_speed.timer = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = this.update_in(cx, |v, w, cx| {
                if v.hold_speed.origin.is_some()
                    && v.can_hold_speed(w)
                    && let Some(connection) = v.commands.as_ref()
                {
                    connection.set_speed_hold(Some(target));
                    v.hold_speed.paused = v.output.playback.paused;
                    if v.hold_speed.paused {
                        v.send(Command::SetPaused(false));
                    }
                    v.hold_speed.active = true;
                    v.hold_speed.swallow_click = !keyboard;
                    v.linger(cx);
                }
            });
        }));
    }

    pub(crate) fn hold_speed_motion(&mut self, e: &MouseMoveEvent, window: &Window) {
        let Some(origin) = self.hold_speed.origin else {
            return;
        };
        if self.hold_speed.keyboard {
            return;
        }
        let viewport = crate::title_bar::room(window);
        let outside = e.position.x < px(0.)
            || e.position.x >= viewport.width
            || e.position.y < px(0.)
            || e.position.y >= viewport.height;
        let dx = f32::from(e.position.x - origin.x).abs();
        let dy = f32::from(e.position.y - origin.y).abs();
        let dragged = !self.hold_speed.active && (dx > 12. || dy > 12.);
        if outside || dragged || e.pressed_button != Some(MouseButton::Left) {
            self.hold_speed.swallow_click |= outside || dragged;
            self.cancel_hold_speed();
        }
    }

    pub(crate) fn cancel_hold_speed(&mut self) {
        self.hold_speed.origin = None;
        self.hold_speed.timer = None;
        if std::mem::take(&mut self.hold_speed.active)
            && let Some(connection) = self.commands.as_ref()
        {
            connection.set_speed_hold(None);
            if std::mem::take(&mut self.hold_speed.paused) {
                self.dispatch(Command::SetPaused(true));
            }
        }
    }

    pub(crate) fn consume_hold_click(&mut self) -> bool {
        std::mem::take(&mut self.hold_speed.swallow_click)
    }
}
