//! The top bar's selection pill (`JellySpring.kt`, `JellyMotion.kt`, `JellyDrawing.kt`): it slides
//! between the tabs, stretches while it is fast and swells under a press.

/// An analytic damped spring, stepped by the time between two frames.
#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
    stiffness: f32,
    damping: f32,
}
impl Spring {
    fn new(value: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value,
            velocity: 0.,
            stiffness,
            damping,
        }
    }
    fn rests(&self, target: f32) -> bool {
        (self.value - target).abs() < 1e-4 && self.velocity.abs() < 1e-4
    }
    fn snap(&mut self, target: f32) {
        self.value = target;
        self.velocity = 0.;
    }
    fn advance(&mut self, target: f32, seconds: f32) {
        if self.rests(target) {
            return self.snap(target);
        }
        let away = self.value - target;
        let frequency = self.stiffness.sqrt();
        if self.damping == 1. {
            let decay = (-frequency * seconds).exp();
            let push = self.velocity + frequency * away;
            self.value = target + (away + push * seconds) * decay;
            self.velocity = (self.velocity - frequency * push * seconds) * decay;
        } else {
            let damping = self.damping * frequency;
            let damped = frequency * (1. - self.damping * self.damping).sqrt();
            let decay = (-damping * seconds).exp();
            let (sine, cosine) = (damped * seconds).sin_cos();
            let position = (self.velocity + damping * away) / damped;
            let velocity = (damping * self.velocity + self.stiffness * away) / damped;
            self.value = target + decay * (away * cosine + position * sine);
            self.velocity = decay * (self.velocity * cosine - velocity * sine);
        }
    }
}

fn rubber_band(distance: f32, dimension: f32) -> f32 {
    if distance == 0. || dimension <= 0. {
        return 0.;
    }
    let damped = (1. - 1. / (distance.abs() * 0.14 / dimension + 1.)) * dimension;
    damped.copysign(distance)
}

/// How far the whole bar leans after a drag, at most 4 px.
fn panel_offset(raw: f32, width: f32) -> f32 {
    if width <= 0. || raw == 0. {
        return 0.;
    }
    let share = (raw / width).clamp(-1., 1.);
    4_f32.copysign(share) * super::motion::bezier(0., 0., 0.58, 1., share.abs())
}

/// What one frame draws.
#[derive(Clone, Copy, Debug)]
pub(super) struct Frame {
    /// The tab under the pill, between two of them while it moves.
    pub position: f32,
    pub pill_width: f32,
    pub pill_height: f32,
    pub content: f32,
    pub lean: f32,
    pub track: f32,
    pub drop: f32,
    pub press_x: f32,
    pub glow: f32,
}

const COUNT: f32 = 4.;
const LAST: f32 = COUNT - 1.;
/// `18 / (2 * sqrt(240 * 0.9))`.
const TRACK_DAMPING: f32 = 0.612_372_4;
const TRACK_STIFFNESS: f32 = 240. / 0.9;

pub(super) struct Jelly {
    position: Spring,
    speed: Spring,
    press: Spring,
    width: Spring,
    height: Spring,
    panel: Spring,
    track_y: Spring,
    track_press: Spring,
    glow: Spring,
    target: f32,
    pressed: f32,
    shape: f32,
    releasing: bool,
    down_x: f32,
    press_x: f32,
    start: (f32, f32, f32),
    moved: f32,
    bar: (f32, f32),
    pub(super) dragging: bool,
    pub(super) running: bool,
}
impl Jelly {
    pub(super) fn new(index: usize) -> Self {
        Self {
            position: Spring::new(index as f32, 1000., 1.),
            speed: Spring::new(0., 300., 0.5),
            press: Spring::new(0., 1000., 1.),
            width: Spring::new(1., 250., 0.6),
            height: Spring::new(1., 250., 0.7),
            panel: Spring::new(0., 300., 1.),
            track_y: Spring::new(0., TRACK_STIFFNESS, TRACK_DAMPING),
            track_press: Spring::new(1., TRACK_STIFFNESS, TRACK_DAMPING),
            glow: Spring::new(0., TRACK_STIFFNESS, TRACK_DAMPING),
            target: index as f32,
            pressed: 0.,
            shape: 1.,
            releasing: false,
            down_x: 0.,
            press_x: 0.,
            start: (0., 0., 0.),
            moved: 0.,
            bar: (0., 48.),
            dragging: false,
            running: false,
        }
    }
    fn tab(&self) -> f32 {
        ((self.bar.0 - 8.) / COUNT).max(0.)
    }
    pub(super) fn resize(&mut self, width: f32, height: f32) {
        self.bar = (width, height);
        if !self.dragging {
            self.press_x = width / 2.;
        }
    }
    /// Slides to a tab that was chosen in another way.
    pub(super) fn select(&mut self, index: usize) {
        self.dragging = false;
        self.panel.velocity = 0.;
        self.target = (index as f32).min(LAST);
        self.releasing = true;
        self.pressed = 0.;
        self.shape = 1.;
        self.running = true;
    }
    pub(super) fn goal(&self) -> f32 {
        self.target
    }
    pub(super) fn begin(&mut self, x: f32) {
        self.down_x = x;
        self.press_x = x.clamp(0., self.bar.0);
        self.moved = 0.;
        if self.tab() > 0. {
            self.target = ((x - 4.) / self.tab()).floor().clamp(0., LAST);
        }
        self.start = (self.target, self.panel.value, self.track_y.value);
        self.dragging = true;
        self.releasing = false;
        self.pressed = 1.;
        self.shape = 1.3;
        self.panel.velocity = 0.;
        self.running = true;
    }
    pub(super) fn drag(&mut self, dx: f32, dy: f32) {
        if !self.dragging || self.tab() <= 0. {
            return;
        }
        self.target = (self.start.0 + dx / self.tab()).clamp(0., LAST);
        self.panel.snap(self.start.1 + dx);
        self.track_y
            .snap(self.start.2 + rubber_band(dy, self.bar.1) * 0.25);
        self.press_x = (self.down_x + dx).clamp(0., self.bar.0);
        self.moved = self.moved.max(dx.abs()).max(dy.abs());
    }
    /// The tab the released pill goes to.
    pub(super) fn finish(&mut self) -> usize {
        let index = if self.moved < 4. {
            self.start.0
        } else {
            (self.target + 0.5).floor().clamp(0., LAST)
        };
        self.dragging = false;
        self.panel.velocity = 0.;
        self.target = index;
        self.releasing = true;
        self.running = true;
        index as usize
    }
    pub(super) fn advance(&mut self, seconds: f32) {
        let delta = seconds.clamp(0., 0.064);
        self.position.advance(self.target, delta);
        let speed = if self.dragging {
            self.position.velocity / LAST
        } else {
            0.
        };
        self.speed.advance(speed, delta);
        if self.releasing && (self.position.value - self.target).abs() < LAST * 0.025 {
            self.releasing = false;
            self.pressed = 0.;
            self.shape = 1.;
        }
        self.press.advance(self.pressed, delta);
        self.width.advance(self.shape, delta);
        self.height.advance(self.shape, delta);
        self.track_press
            .advance(if self.dragging { 1.025 } else { 1. }, delta);
        self.glow.advance(if self.dragging { 1. } else { 0. }, delta);
        if !self.dragging {
            self.panel.advance(0., delta);
            self.track_y.advance(0., delta);
        }
        self.running = self.dragging
            || self.releasing
            || !self.position.rests(self.target)
            || [&self.speed, &self.press, &self.panel, &self.track_y, &self.glow]
                .iter()
                .any(|spring| !spring.rests(0.))
            || [&self.width, &self.height, &self.track_press]
                .iter()
                .any(|spring| !spring.rests(1.));
        if !self.running {
            self.settle();
        }
    }
    /// With reduced motion the pill is simply there.
    pub(super) fn settle(&mut self) {
        self.position.snap(self.target);
        for spring in [
            &mut self.speed,
            &mut self.press,
            &mut self.panel,
            &mut self.track_y,
            &mut self.glow,
        ] {
            spring.snap(0.);
        }
        for spring in [&mut self.width, &mut self.height, &mut self.track_press] {
            spring.snap(1.);
        }
        self.releasing = false;
        self.running = false;
    }
    pub(super) fn frame(&self) -> Frame {
        let speed = self.speed.value / 10.;
        Frame {
            position: self.position.value,
            pill_width: self.width.value / (1. - (speed * 0.75).clamp(-0.2, 0.2)),
            pill_height: self.height.value * (1. - (speed * 0.25).clamp(-0.2, 0.2)),
            content: 1. + 0.2 * self.press.value,
            lean: panel_offset(self.panel.value, self.bar.0),
            track: self.track_press.value,
            drop: self.track_y.value,
            press_x: self.press_x,
            glow: self.glow.value.clamp(0., 1.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(jelly: &mut Jelly) -> usize {
        let mut frames = 0;
        while jelly.running && frames < 1_000 {
            jelly.advance(1. / 60.);
            frames += 1;
        }
        frames
    }

    #[test]
    fn a_chosen_tab_draws_the_pill_there_and_the_bar_comes_to_rest() {
        let mut jelly = Jelly::new(0);
        jelly.resize(200., 48.);
        jelly.select(2);
        jelly.advance(1. / 60.);
        assert!(jelly.frame().position > 0. && jelly.frame().position < 2.);
        assert!(run(&mut jelly) < 180);
        let frame = jelly.frame();
        assert_eq!((frame.position, frame.pill_width, frame.glow), (2., 1., 0.));
    }

    #[test]
    fn a_press_picks_the_tab_under_it_and_a_drag_the_one_it_ends_on() {
        let mut jelly = Jelly::new(0);
        jelly.resize(200., 48.);
        jelly.begin(150.);
        jelly.drag(2., 1.);
        assert_eq!(jelly.finish(), 3);
        run(&mut jelly);
        jelly.begin(20.);
        jelly.advance(0.1);
        assert!(jelly.frame().content > 1. && jelly.frame().glow > 0.);
        jelly.drag(60., 0.);
        assert_eq!(jelly.finish(), 1);
        jelly.settle();
        assert_eq!(jelly.frame().position, 1.);
        assert!(!jelly.running);
    }
}
