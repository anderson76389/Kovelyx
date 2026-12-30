//! A picture that burns away (`DisintegrationEffect.kt`): a wavy front sweeps over it from the
//! top right, and what it passes leaves as grains that rise, drift and fade.
use gpui::{Bounds, ContentMask, Pixels, RenderImage, Window, fill, point, px, rgba, size};
use std::{f32::consts::TAU, sync::Arc, time::Duration};

pub(super) const LENGTH: Duration = Duration::from_millis(1_500);
const LIFE: f32 = 0.5;
/// The release draws 130 columns with one draw call; here each grain is a quad of its own.
const COLUMNS: usize = 72;
const STRIPS: usize = 28;

struct Grain {
    x: f32,
    y: f32,
    color: u32,
    delay: f32,
    drift: f32,
    speed: f32,
    swirl: (f32, f32, f32),
}

pub(super) struct Ash {
    image: Arc<RenderImage>,
    wave: f32,
    cell: (f32, f32),
    grains: Vec<Grain>,
}

/// A small seeded generator; the look only needs its numbers to differ.
struct Dice(u32);
impl Dice {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f32 / u32::MAX as f32
    }
}

fn wave(y: f32, phase: f32) -> f32 {
    (y * TAU * 1.15 + phase).sin() * 0.045 + (y * TAU * 2.4 + phase * 1.7).sin() * 0.02
}
fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

impl Ash {
    /// `ratio` is the height of the shown picture over its width; the image covers it.
    pub(super) fn new(image: Arc<RenderImage>, ratio: f32, seed: u32) -> Option<Self> {
        let pixels = image.as_bytes(0)?;
        let (width, height) = (image.size(0).width.0 as usize, image.size(0).height.0 as usize);
        if width == 0 || height == 0 || pixels.len() < width * height * 4 {
            return None;
        }
        let rows = ((COLUMNS as f32 * ratio) as usize).clamp(8, COLUMNS * 2);
        // The part of the image that a cover fit shows.
        let own = height as f32 / width as f32;
        let (part_x, part_y) = if own > ratio {
            (1., ratio / own)
        } else {
            (own / ratio, 1.)
        };
        let mut dice = Dice(seed);
        let phase = dice.next() * TAU;
        let mut grains = Vec::with_capacity(COLUMNS * rows);
        for index in 0..COLUMNS * rows {
            let x = ((index % COLUMNS) as f32 + 0.5) / COLUMNS as f32;
            let y = ((index / COLUMNS) as f32 + 0.5) / rows as f32;
            let from_x = ((0.5 + (x - 0.5) * part_x) * (width - 1) as f32) as usize;
            let from_y = ((0.5 + (y - 0.5) * part_y) * (height - 1) as f32) as usize;
            let at = (from_y.min(height - 1) * width + from_x.min(width - 1)) * 4;
            let shade = 0.8 + dice.next() * 0.34;
            let tone = |value: u8| (f32::from(value) * shade).clamp(0., 255.) as u32;
            // The renderer keeps blue first.
            let color = tone(pixels[at + 2]) << 16 | tone(pixels[at + 1]) << 8 | tone(pixels[at]);
            let front = 0.52 * (1. - y) + 0.48 * x + wave(y, phase);
            grains.push(Grain {
                x,
                y,
                color,
                delay: ((1. - front) * (1. - LIFE) - dice.next() * 0.05).clamp(0., 1. - LIFE),
                drift: 0.55 + (dice.next() - 0.4) * 1.3,
                speed: 0.7 + dice.next() * 0.7,
                swirl: (
                    dice.next() * TAU,
                    1.1 + dice.next() * 1.8,
                    0.6 + dice.next() * 0.9,
                ),
            });
        }
        Some(Self {
            image,
            wave: phase,
            cell: (1. / COLUMNS as f32, 1. / rows as f32),
            grains,
        })
    }

    /// Draws the picture at `progress`, from 0 to 1. Grains leave its bounds.
    pub(super) fn paint(&self, area: Bounds<Pixels>, radius: Pixels, progress: f32, window: &mut Window) {
        let (width, height) = (f32::from(area.size.width), f32::from(area.size.height));
        let threshold = 1. - progress / (1. - LIFE);
        if threshold > -0.1 {
            let placed = gpui::ObjectFit::Cover.get_bounds(area, self.image.size(0));
            for strip in 0..STRIPS {
                let y = (strip as f32 + 0.5) / STRIPS as f32;
                let edge = (threshold - 0.52 * (1. - y) - wave(y, self.wave)) / 0.48;
                let part = Bounds::new(
                    area.origin + point(px(0.), px(height * strip as f32 / STRIPS as f32)),
                    size(px(width * edge.clamp(0., 1.)), px(height / STRIPS as f32 + 0.5)),
                );
                window.with_content_mask(Some(ContentMask { bounds: part }), |window| {
                    let _ = window.paint_image(area, placed, radius.into(), self.image.clone(), 0, false);
                });
            }
        }
        for grain in &self.grains {
            let life = (progress - grain.delay) / LIFE;
            if life <= 0. || life >= 1. {
                continue;
            }
            let alpha = 1. - smooth(0.45, 1., life);
            if alpha < 0.02 {
                continue;
            }
            let fast = life * life;
            let soft = life * life * (3. - 2. * life);
            let rise = height * 1.2 * grain.speed * (0.15 * soft + 0.85 * fast * (1. + 0.4 * life));
            let (phase, frequency, reach) = grain.swirl;
            let own = phase + life * TAU * frequency;
            let flow = (grain.x * 2.3 + grain.y * 3.7) * TAU + progress * TAU;
            let aside = (flow.sin() * 0.65 + own.sin() * reach + (flow * 0.5 + life * TAU * 1.3).cos() * 0.4)
                * width
                * 0.14
                * soft;
            let up =
                ((flow * 0.8).cos() * 0.5 + (own * 0.7 + 1.3).sin() * reach * 0.6) * height * 0.05 * soft;
            let scale = 1. - 0.4 * soft;
            let (w, h) = (
                (self.cell.0 * width + 0.6) * scale,
                (self.cell.1 * height + 0.6) * scale,
            );
            let x = grain.x * width + grain.drift * fast * width * 0.6 + aside;
            let y = grain.y * height - rise + up;
            window.paint_quad(fill(
                Bounds::new(
                    area.origin + point(px(x - w / 2.), px(y - h / 2.)),
                    size(px(w), px(h)),
                ),
                rgba(grain.color << 8 | (alpha * 255.) as u32),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_front_starts_at_the_top_right() {
        let pixels = image::RgbaImage::from_pixel(8, 12, image::Rgba([10, 20, 30, 255]));
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]));
        let ash = Ash::new(image, 1.5, 7).unwrap();
        assert_eq!(ash.grains.len(), COLUMNS * 108);
        let (first, last) = (&ash.grains[COLUMNS - 1], &ash.grains[ash.grains.len() - COLUMNS]);
        assert!(first.delay < 0.1 && last.delay > 0.35);
        assert!(ash.grains.iter().all(|g| (0. ..=1. - LIFE).contains(&g.delay)));
    }
}
