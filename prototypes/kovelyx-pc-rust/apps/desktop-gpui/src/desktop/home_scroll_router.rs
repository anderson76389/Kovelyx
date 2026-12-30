//! Original client-layer axis policy. Never transposes deltas.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Started,
    Moved,
    Ended,
    Cancelled,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Axis {
    Horizontal,
    Vertical,
}
#[derive(Default)]
pub struct Router {
    axis: Option<Axis>,
    last_ms: Option<u64>,
    last_vertical: f32,
    horizontal_accum: f32,
    pulses: u8,
    sign: f32,
}
impl Router {
    fn clear(&mut self) {
        *self = Self::default();
    }
    pub fn route(&mut self, x: f32, y: f32, precise: bool, shift: bool, phase: Phase, ms: u64) -> (f32, f32) {
        if !x.is_finite() || !y.is_finite() {
            self.clear();
            return (0., 0.);
        }
        if phase == Phase::Cancelled {
            self.clear();
            return (0., 0.);
        }
        if phase == Phase::Ended {
            let axis = self.axis;
            self.clear();
            return match axis {
                Some(Axis::Horizontal) => (x, 0.),
                Some(Axis::Vertical) => (0., y),
                None => (0., 0.),
            };
        }
        let fresh = phase == Phase::Started || self.last_ms.is_none_or(|last| ms.saturating_sub(last) >= 120);
        if fresh {
            self.clear();
        }
        if x == 0. && y == 0. {
            return (0., 0.);
        }
        self.last_ms = Some(ms);
        let dominant = if x.abs() > y.abs() {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        if precise {
            let axis = self.axis.unwrap_or(dominant);
            let opposite = if axis == Axis::Vertical { x.abs() } else { y.abs() };
            let current = if axis == Axis::Vertical { y.abs() } else { x.abs() };
            let use_axis = if dominant != axis && opposite >= 6. && opposite >= current * 1.9 {
                dominant
            } else {
                axis
            };
            self.axis = Some(use_axis);
            return if use_axis == Axis::Horizontal {
                (x, 0.)
            } else {
                (0., y)
            };
        }
        // Wheel messages on Windows are axis-pure, Moved-only, and may split
        // diagonal motion into adjacent horizontal and vertical messages.
        // Never transpose Y into X. Vertical wins diagonal ties and actual
        // vertical input. Shift-X is a deliberate horizontal wheel gesture.
        if dominant == Axis::Vertical {
            self.axis = Some(Axis::Vertical);
            self.last_vertical = y.abs();
            self.horizontal_accum = 0.;
            self.pulses = 0;
            self.sign = 0.;
            return (0., y);
        }
        if shift || self.axis != Some(Axis::Vertical) {
            self.axis = Some(Axis::Horizontal);
            return (x, 0.);
        }
        // Within 120ms of vertical wheel motion, one tiny horizontal pulse
        // is not reliable intent. Require directional evidence; release
        // only current delta instead of replaying accumulated ignored jitter.
        if self.sign != x.signum() {
            self.sign = x.signum();
            self.horizontal_accum = 0.;
            self.pulses = 0;
        }
        self.horizontal_accum += x.abs();
        self.pulses = self.pulses.saturating_add(1);
        let threshold = (self.last_vertical * 1.5).max(0.75);
        if x.abs() >= threshold || (self.pulses >= 2 && self.horizontal_accum >= threshold) {
            self.axis = Some(Axis::Horizontal);
            (x, 0.)
        } else {
            (0., 0.)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_jitter_and_intent() {
        let mut r = Router::default();
        assert_eq!(r.route(0., -2., false, false, Phase::Moved, 0), (0., -2.));
        assert_eq!(r.route(-0.2, 0., false, false, Phase::Moved, 20), (0., 0.));
        assert_eq!(r.route(-0.2, 0., false, false, Phase::Moved, 40), (0., 0.));
        assert_eq!(r.route(-3., 0., false, false, Phase::Moved, 60), (-3., 0.));
        assert_eq!(r.route(0., -1., false, false, Phase::Moved, 70), (0., -1.));
        assert_eq!(r.route(-0.2, 0., false, true, Phase::Moved, 80), (-0.2, 0.));
    }
    #[test]
    fn line_diagonal_tie_and_gap() {
        let mut r = Router::default();
        assert_eq!(r.route(-1., -1., false, false, Phase::Moved, 0), (0., -1.));
        assert_eq!(r.route(-1., 0., false, false, Phase::Moved, 130), (-1., 0.));
    }
    #[test]
    fn precise_end_cancels_and_switches() {
        let mut r = Router::default();
        assert_eq!(r.route(-4., -30., true, false, Phase::Started, 0), (0., -30.));
        assert_eq!(r.route(-4., -1., true, false, Phase::Moved, 10), (0., -1.));
        assert_eq!(r.route(-2., -1., true, false, Phase::Ended, 20), (0., -1.));
        assert_eq!(r.route(-2., -1., true, false, Phase::Ended, 21), (0., 0.));
        assert_eq!(r.route(-40., -2., true, false, Phase::Started, 30), (-40., 0.));
        assert_eq!(r.route(-2., -40., true, false, Phase::Moved, 40), (0., -40.));
        assert_eq!(r.route(-1., -1., true, false, Phase::Cancelled, 50), (0., 0.));
    }
}
