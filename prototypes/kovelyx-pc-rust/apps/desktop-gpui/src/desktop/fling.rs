//! How fast a released pointer was moving and how far that carries a list: Compose's `Lsq2`
//! velocity tracker with the desktop drag estimator over it (`ShelfComponents.kt`), and its spline
//! decay (`FlingCalculator`).
use std::{collections::VecDeque, sync::OnceLock, time::Duration};

const STOPPED: f32 = 40.;
const WINDOW: f32 = 100.;
const JITTER: f32 = 4.;
const SAMPLES: usize = 20;
const SLOWEST: f32 = 50.;
const FASTEST: f32 = 8_000.;

/// Positions along one axis with their times in milliseconds.
#[derive(Clone, Default)]
pub(super) struct Tracker {
    points: VecDeque<(f32, f32)>,
}
impl Tracker {
    pub(super) fn reset(&mut self) {
        self.points.clear();
    }
    pub(super) fn add(&mut self, time: f32, position: f32) {
        if self.points.len() == SAMPLES {
            self.points.pop_front();
        }
        self.points.push_back((time, position));
    }
    /// The slope, in pixels per second, of the curve that fits the last 100 ms best.
    pub(super) fn velocity(&self) -> f32 {
        let Some(&(newest, _)) = self.points.back() else {
            return 0.;
        };
        let mut last = newest;
        let mut fit: Vec<(f32, f32)> = Vec::new();
        for &(time, position) in self.points.iter().rev() {
            if newest - time > WINDOW || last - time > STOPPED {
                break;
            }
            last = time;
            fit.push((time - newest, position));
        }
        if fit.len() < 2 {
            return 0.;
        }
        let slope = if fit.len() > 2 { slope::<3>(&fit) } else { None };
        let velocity = slope.or_else(|| self::slope::<2>(&fit)).unwrap_or(0.) * 1_000.;
        if velocity.is_finite() { velocity } else { 0. }
    }
}

/// The first coefficient of the least-squares polynomial with `N` coefficients.
fn slope<const N: usize>(points: &[(f32, f32)]) -> Option<f32> {
    let mut rows = [[0_f64; 4]; 3];
    for (row, line) in rows.iter_mut().enumerate().take(N) {
        for &(x, y) in points {
            let (x, y) = (f64::from(x), f64::from(y));
            for (column, cell) in line.iter_mut().enumerate().take(N) {
                *cell += x.powi((row + column) as i32);
            }
            line[N] += y * x.powi(row as i32);
        }
    }
    for column in 0..N {
        let pivot = (column..N).max_by(|a, b| rows[*a][column].abs().total_cmp(&rows[*b][column].abs()))?;
        if rows[pivot][column].abs() < 1e-12 {
            return None;
        }
        rows.swap(column, pivot);
        let divisor = rows[column][column];
        for cell in &mut rows[column][column..=N] {
            *cell /= divisor;
        }
        let line = rows[column];
        for (row, other) in rows.iter_mut().enumerate().take(N) {
            if row != column {
                let factor = other[column];
                for (cell, base) in other[column..=N].iter_mut().zip(&line[column..=N]) {
                    *cell -= factor * base;
                }
            }
        }
    }
    Some(rows[1][N] as f32)
}

/// `DesktopDragVelocityEstimator`: a pause before the release stops the list, a tremble does not
/// turn it round, and the average over the last 100 ms stands in for a fit that gives nothing.
#[derive(Clone, Default)]
pub(super) struct Estimator {
    samples: VecDeque<(f32, f32, f32)>,
    last: f32,
    sign: f32,
    opposite: f32,
    position: f32,
    tracker: Tracker,
}
impl Estimator {
    pub(super) fn start(&mut self, time: f32) {
        *self = Self {
            last: time,
            ..Default::default()
        };
        self.tracker.add(time, 0.);
    }
    fn push(&mut self, start: f32, end: f32, delta: f32) {
        if end <= start {
            return;
        }
        if self.samples.len() == 32 {
            self.samples.pop_front();
        }
        self.samples.push_back((start, end, delta));
    }
    pub(super) fn add(&mut self, time: f32, delta: f32) {
        let gap = time - self.last;
        if delta == 0. || gap < 0. {
            return;
        }
        if gap >= STOPPED {
            self.start(time);
            self.sign = delta.signum();
            self.position = delta;
            self.tracker.add(time, delta);
            return;
        }
        let previous = self.last;
        if self.sign != 0. && delta.signum() != self.sign {
            self.opposite += delta;
            if self.opposite.abs() < JITTER {
                return;
            }
            let turned = std::mem::take(&mut self.opposite);
            self.samples.clear();
            self.tracker.reset();
            self.sign = turned.signum();
            self.tracker.add(previous, 0.);
            self.position = turned;
            self.tracker.add(time, turned);
            self.push(previous, time, turned);
            self.last = time;
            return;
        }
        self.opposite = 0.;
        if delta.abs() >= JITTER || self.sign == 0. {
            self.sign = delta.signum();
        }
        self.position += delta;
        self.tracker.add(time, self.position);
        self.push(previous, time, delta);
        self.last = time;
    }
    pub(super) fn velocity(&self, released: f32) -> f32 {
        if released - self.last >= STOPPED {
            return 0.;
        }
        let recent: Vec<_> = self
            .samples
            .iter()
            .filter(|(_, end, delta)| *end >= released - WINDOW && *delta != 0.)
            .collect();
        let mut velocity = self.tracker.velocity().clamp(-FASTEST, FASTEST);
        if let (Some(first), Some(last)) = (recent.first(), recent.last())
            && last.1 > first.0
            && recent
                .iter()
                .all(|(_, _, delta)| delta.signum() == first.2.signum())
        {
            let moved: f32 = recent.iter().map(|(_, _, delta)| delta).sum();
            let average = (moved * 1_000. / (last.1 - first.0)).clamp(-FASTEST, FASTEST);
            if velocity == 0. || velocity.signum() != average.signum() {
                velocity = average;
            }
        }
        if velocity.abs() >= SLOWEST { velocity } else { 0. }
    }
}

const POINTS: usize = 100;
const FRICTION: f64 = 0.015;

fn spline() -> &'static [f32; POINTS + 1] {
    static SPLINE: OnceLock<[f32; POINTS + 1]> = OnceLock::new();
    SPLINE.get_or_init(|| {
        let mut positions = [1.; POINTS + 1];
        let mut low = 0.;
        for (i, position) in positions.iter_mut().enumerate().take(POINTS) {
            let wanted = i as f64 / POINTS as f64;
            let mut high = 1.;
            loop {
                let x = (low + high) / 2.;
                let bend = 3. * x * (1. - x);
                let time = bend * ((1. - x) * 0.175 + x * 0.350_000_02) + x * x * x;
                if (time - wanted).abs() < 1e-5 {
                    *position = (bend * ((1. - x) * 0.5 + x) + x * x * x) as f32;
                    break;
                }
                if time > wanted {
                    high = x;
                } else {
                    low = x;
                }
            }
        }
        positions
    })
}

/// The way a list still goes after it was let go.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fling {
    distance: f32,
    pub(super) length: Duration,
}
impl Fling {
    pub(super) fn new(velocity: f32) -> Option<Self> {
        if velocity == 0. || !velocity.is_finite() {
            return None;
        }
        let physical = 386.0878 * 160. * 0.84;
        let rate = 0.78_f64.ln() / 0.9_f64.ln();
        let slowing = (0.35 * f64::from(velocity.abs()) / (FRICTION * physical)).ln();
        let length = (1_000. * (slowing / (rate - 1.)).exp()).trunc();
        let distance = FRICTION * physical * (slowing * rate / (rate - 1.)).exp();
        (length > 0. && distance.is_finite()).then(|| Self {
            distance: (distance as f32).copysign(velocity),
            length: Duration::from_millis(length as u64),
        })
    }
    pub(super) fn at(&self, elapsed: Duration) -> f32 {
        let share = (elapsed.as_secs_f32() / self.length.as_secs_f32()).clamp(0., 1.) * POINTS as f32;
        let (index, points) = (share as usize, spline());
        if index >= POINTS {
            return self.distance;
        }
        self.distance * (points[index] + (points[index + 1] - points[index]) * (share - index as f32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drag(steps: &[(f32, f32)]) -> Estimator {
        let mut estimator = Estimator::default();
        estimator.start(0.);
        for &(time, delta) in steps {
            estimator.add(time, delta);
        }
        estimator
    }

    #[test]
    fn a_steady_drag_is_as_fast_as_it_looks() {
        let steps: Vec<_> = (1..=10).map(|i| (i as f32 * 8., 8.)).collect();
        let velocity = drag(&steps).velocity(84.);
        assert!((velocity - 1_000.).abs() < 20., "{velocity}");
    }

    #[test]
    fn a_pause_stops_the_list_and_a_tremble_does_not_turn_it() {
        let mut steps: Vec<_> = (1..=10).map(|i| (i as f32 * 8., 8.)).collect();
        assert_eq!(drag(&steps).velocity(121.), 0.);
        steps.push((88., -2.));
        assert!(drag(&steps).velocity(92.) > 500.);
        steps.extend([(96., -9.), (104., -9.), (112., -9.)]);
        assert!(drag(&steps).velocity(114.) < -500.);
        assert_eq!(drag(&[(8., 0.2), (16., 0.2)]).velocity(20.), 0.);
    }

    #[test]
    fn a_fling_slows_down_to_its_end() {
        let fling = Fling::new(-2_000.).unwrap();
        assert!(fling.length > Duration::from_millis(500) && fling.length < Duration::from_secs(3));
        let half = fling.at(fling.length / 2);
        assert!(half < fling.at(fling.length) * 0.75);
        assert_eq!(fling.at(fling.length * 2), fling.distance);
        assert!(fling.at(Duration::ZERO).abs() < 0.1);
        assert!(Fling::new(0.).is_none());
        assert!(Fling::new(8_000.).unwrap().distance > -fling.distance * 5.);
    }
}
