//! The mouse wheel, as Compose has it on a desktop: a notch moves a list by a part of what the list
//! shows (`WindowsWinUIConfig`, `LinuxGnomeConfig`), and the list goes there at an even pace
//! (`MouseWheelScrollingLogic`). GPUI goes on by lines of text, at once.
use super::{
    frame_clock,
    spatial::{List, Spatial},
};
use gpui::{
    App, Canvas, Modifiers, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, TouchPhase, Window,
    canvas, point, prelude::*, px,
};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

/// What the system makes of a notch.
const NOTCH: f32 = 3.;
/// `AnimationThreshold`: this much of the way is done at once.
const JUMP: f32 = 6.;
/// `MaxAnimationDuration`. A shorter way takes a millisecond for each pixel (`AnimationSpeed`).
const LONGEST: f32 = 100.;

/// How far a line of the wheel moves a list that shows this much, on a screen of this scale.
fn line(shows: f32, scale: f32) -> f32 {
    if cfg!(target_os = "macos") {
        10.
    } else if cfg!(target_os = "linux") {
        (shows * scale).sqrt() / scale
    } else {
        shows / 20.
    }
}

/// The way from the last notch on.
struct Run {
    since: Instant,
    length: Duration,
    /// What was to go at its start, without the jump.
    from: f32,
}

/// What one list still has to go. Another list under the pointer starts a way of its own.
#[derive(Default)]
struct Way {
    id: u64,
    list: Option<List>,
    /// It goes along the horizontal axis of the wheel.
    level: bool,
    left: f32,
    at: Point<Pixels>,
    modifiers: Modifiers,
    run: Option<Run>,
}
impl Way {
    /// Another notch. What was still to go is added to it.
    fn add(&mut self, by: f32, now: Instant) {
        self.left += by;
        let far = self.left.abs();
        let rest = (1. - JUMP / far.max(JUMP)).max(0.);
        self.run = Some(Run {
            since: now,
            length: Duration::from_millis((far * rest).round().min(LONGEST) as u64),
            from: self.left * rest,
        });
    }
    /// The next part of the way, and whether that is all of it.
    fn go(&mut self, now: Instant) -> (f32, bool) {
        let Some(run) = &self.run else {
            return (std::mem::take(&mut self.left), true);
        };
        let gone = now.saturating_duration_since(run.since);
        if gone >= run.length {
            self.run = None;
            return (std::mem::take(&mut self.left), true);
        }
        let left = run.from * (1. - gone.as_secs_f32() / run.length.as_secs_f32());
        let part = self.left - left;
        self.left = left;
        (part, false)
    }
}

/// How far a notch moves a list of this height.
pub(super) fn notch(height: f32) -> f32 {
    NOTCH * line(height, 1.)
}

#[derive(Default)]
struct Ways {
    ways: Vec<Way>,
    last: u64,
    /// What is less than a pixel of the screen waits for the next event, for each axis of the wheel.
    owed: [f32; 2],
}
impl Ways {
    /// Whole pixels of the screen, so that a list comes to rest on one.
    fn whole(&mut self, by: f32, level: bool, scale: f32) -> f32 {
        let owed = &mut self.owed[usize::from(level)];
        let all = by * scale + *owed;
        *owed = all - all.round();
        all.round() / scale
    }
    /// Returns the way of this list when it only starts now.
    fn add(&mut self, by: f32, way: Way, now: Instant) -> Option<u64> {
        let same = |known: &&mut Way| (known.list, known.level) == (way.list, way.level);
        if let Some(known) = self.ways.iter_mut().find(same) {
            (known.at, known.modifiers) = (way.at, way.modifiers);
            known.add(by, now);
            return None;
        }
        self.last += 1;
        let id = self.last;
        let mut way = Way { id, ..way };
        way.add(by, now);
        self.ways.push(way);
        Some(id)
    }
}

#[derive(Clone, Default)]
pub(super) struct Wheel(Rc<RefCell<Ways>>);
impl Wheel {
    /// Takes the notches of the wheel over the whole window and gives its lists small steps instead.
    pub(super) fn area(&self, spatial: &Spatial) -> Canvas<()> {
        let (wheel, spatial) = (self.clone(), spatial.clone());
        canvas(
            |_, _, _| (),
            move |_, (), window, _| {
                window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                    let ScrollDelta::Lines(lines) = event.delta else {
                        return;
                    };
                    let keys = event.modifiers;
                    if !phase.capture() || keys.control || keys.platform || keys.alt {
                        return;
                    }
                    cx.stop_propagation();
                    let (scale, still) = (window.scale_factor(), cx.reduce_motion());
                    for (level, lines) in [(true, lines.x), (false, lines.y)] {
                        if lines == 0. {
                            continue;
                        }
                        // With Shift the wheel moves a row.
                        let row = level || keys.shift;
                        let list = spatial.list_under(event.position, row);
                        let shows = list.map_or_else(
                            || {
                                let window = crate::title_bar::room(window);
                                f32::from(if row { window.width } else { window.height })
                            },
                            |list| list.shows(row),
                        );
                        let mut ways = wheel.0.borrow_mut();
                        let by = ways.whole(lines * line(shows, scale), level, scale);
                        if by == 0. {
                            continue;
                        }
                        let way = Way {
                            list,
                            level,
                            at: event.position,
                            modifiers: keys,
                            ..Way::default()
                        };
                        if let Some(id) = ways.add(by, way, frame_clock::now()) {
                            let wheel = wheel.clone();
                            window.on_next_frame(move |window, cx| wheel.go(id, still, window, cx));
                        }
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn go(self, id: u64, still: bool, window: &mut Window, cx: &mut App) {
        frame_clock::begin();
        let (event, done) = {
            let mut ways = self.0.borrow_mut();
            let Some(at) = ways.ways.iter().position(|way| way.id == id) else {
                return;
            };
            let way = &mut ways.ways[at];
            if still {
                way.run = None;
            }
            let (part, done) = way.go(frame_clock::now());
            let (part, none) = (px(part), px(0.));
            let event = ScrollEvent {
                position: way.at,
                delta: ScrollDelta::Pixels(if way.level {
                    point(part, none)
                } else {
                    point(none, part)
                }),
                modifiers: way.modifiers,
                touch_phase: TouchPhase::Moved,
                ..Default::default()
            };
            if done {
                ways.ways.swap_remove(at);
            }
            (event, done)
        };
        window.dispatch_event(PlatformInput::Scroll(event), cx);
        if !done {
            window.on_next_frame(move |window, cx| self.go(id, still, window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_micros(16_667);

    #[test]
    fn a_notch_goes_at_an_even_pace_and_ends_where_it_should() {
        let (mut way, start) = (Way::default(), Instant::now());
        way.add(-120., start);
        let mut parts = Vec::new();
        for n in 1.. {
            let (part, done) = way.go(start + FRAME * n);
            parts.push(part);
            if done {
                break;
            }
        }
        assert!((parts.iter().sum::<f32>() + 120.).abs() < 0.001);
        // 6 at once, and 114 in 100 ms: 19 in each frame.
        assert!(parts.len() == 6 || parts.len() == 7);
        assert!((parts[0] + 25.).abs() < 0.01);
        assert!(parts[1..5].iter().all(|part| (part + 19.).abs() < 0.01));
        assert!(way.run.is_none() && way.left == 0.);
    }

    #[test]
    fn notches_add_up_and_a_small_one_is_done_at_once() {
        let (mut way, start) = (Way::default(), Instant::now());
        way.add(-120., start);
        way.go(start + FRAME);
        way.add(-120., start + FRAME);
        assert!((way.left + 215.).abs() < 0.01);
        assert_eq!(way.run.as_ref().unwrap().length, Duration::from_millis(100));
        way.add(175., start + FRAME);
        assert_eq!(way.run.as_ref().unwrap().length, Duration::from_millis(34));
        let mut small = Way::default();
        small.add(5., start);
        assert_eq!(small.go(start), (5., true));
    }

    #[test]
    fn every_list_goes_its_own_way_and_small_parts_of_a_line_are_kept() {
        let (mut ways, now) = (Ways::default(), Instant::now());
        let to = |level| Way {
            level,
            ..Way::default()
        };
        assert_eq!(ways.add(90., to(true), now), Some(1));
        assert_eq!(ways.add(40., to(false), now), Some(2));
        assert_eq!(ways.add(10., to(true), now), None);
        assert_eq!((ways.ways[0].left, ways.ways[1].left), (100., 40.));
        // A hundred parts of a line go as far as the line.
        let gone: f32 = (0..100).map(|_| ways.whole(0.36, false, 1.25)).sum();
        assert!((gone - 36.).abs() < 0.5);
    }
}
