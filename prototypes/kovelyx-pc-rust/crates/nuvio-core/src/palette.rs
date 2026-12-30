//! Dominant colour of an image, as `kmpalette` (`com.materialkolor.palette` 4.0.0-beta02) computes
//! it for `rememberPainterDominantColorState` on desktop.
//!
//! The pipeline is the one in the library's JVM build:
//!
//! 1. `extractScaledPixels(bitmap, 12544)`: an image larger than 112 × 112 px is drawn into
//!    `ceil(w·s) × ceil(h·s)` with `s = sqrt(12544 / (w·h))` using Skia's default (nearest)
//!    sampling.
//! 2. `Palette.Builder` with the default filter (not black, not white, not near the red "I" line)
//!    and 16 colours runs `ColorCutQuantizer`: an RGB555 histogram, then a median cut that always
//!    splits the box with the largest volume.
//! 3. `DominantColorState` sorts the swatches by population (stable, descending) and takes the
//!    first one.
//!
//! [`dominant_backdrop_blend`] is `dominantBackdropBlendColor`: 42 % of the way from the
//! background to that colour.

/// `Palette.Builder` default `resizeBitmapArea` (112 × 112).
pub const DEFAULT_RESIZE_AREA: u32 = 112 * 112;
/// `Palette.Builder` default `maximumColorCount`.
pub const DEFAULT_MAX_COLORS: usize = 16;
/// `dominantBackdropBlendColor` fraction.
pub const DOMINANT_BACKDROP_BLEND: f32 = 0.42;

const QUANTIZE_WORD_WIDTH: u32 = 5;
const QUANTIZE_WORD_MASK: u32 = (1 << QUANTIZE_WORD_WIDTH) - 1;
const HISTOGRAM_SIZE: usize = 1 << (QUANTIZE_WORD_WIDTH * 3);

const COMPONENT_RED: i32 = -3;
const COMPONENT_GREEN: i32 = -2;
const COMPONENT_BLUE: i32 = -1;

/// A palette swatch: an opaque `0xAARRGGBB` colour and how many pixels it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swatch {
    pub rgb: u32,
    pub population: u32,
}

/// The dominant colour of `pixels` (`0xAARRGGBB`, row-major, `width × height`), or `None` when
/// every colour is filtered out (the caller then keeps its default colour).
pub fn dominant_color(pixels: &[u32], width: u32, height: u32) -> Option<u32> {
    let pixel = |x: u32, y: u32| pixels[(y * width + x) as usize];
    dominant_color_of(pixel, width, height)
}

/// The same for a picture that is held in another way. Only the pixels that count are read.
pub fn dominant_color_of(pixel: impl Fn(u32, u32) -> u32, width: u32, height: u32) -> Option<u32> {
    let (sampled, _, _) = scale_to_area(pixel, width, height, DEFAULT_RESIZE_AREA);
    dominant_swatch(sampled)
}

/// Already sampled by the WebView from the displayed image. Keep the 150 × 84 sample intact
/// even though rounding both edges up puts its area just above the nominal limit.
pub fn artwork_dominant_swatch(rgba: &[u8]) -> Option<u32> {
    let pixels = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| u32::from_be_bytes([px[3], px[0], px[1], px[2]]))
        .collect();
    dominant_swatch(pixels)
}

fn dominant_swatch(pixels: Vec<u32>) -> Option<u32> {
    let mut swatches = quantize(pixels, DEFAULT_MAX_COLORS);
    // `sortedByDescending { it.population }` is stable.
    swatches.sort_by_key(|swatch| std::cmp::Reverse(swatch.population));
    swatches.first().map(|swatch| swatch.rgb)
}

/// `dominantBackdropBlendColor(dominant, background)`: each ARGB channel moves 42 % of the way from
/// `background` to `dominant`. Both are `0xAARRGGBB`.
pub fn dominant_backdrop_blend(dominant: u32, background: u32) -> u32 {
    let channel = |shift: u32| {
        let from = ((background >> shift) & 0xFF) as f32 / 255.0;
        let to = ((dominant >> shift) & 0xFF) as f32 / 255.0;
        let value = from + (to - from) * DOMINANT_BACKDROP_BLEND;
        // `Color(red, green, blue, alpha)` stores floats; CSS needs 8-bit channels.
        ((value.clamp(0.0, 1.0) * 255.0).round() as u32) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

/// `extractScaledPixels`: images within `area` pixels are kept; larger ones are resampled with
/// Skia's nearest sampling (pixel centres) to `ceil(w·s) × ceil(h·s)`.
fn scale_to_area(
    pixel: impl Fn(u32, u32) -> u32,
    width: u32,
    height: u32,
    area: u32,
) -> (Vec<u32>, u32, u32) {
    let total = u64::from(width) * u64::from(height);
    if total <= u64::from(area) {
        let rows = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        return (rows.map(|(x, y)| pixel(x, y)).collect(), width, height);
    }
    let scale = (f64::from(area) / total as f64).sqrt();
    let scaled_width = ((f64::from(width) * scale).ceil() as u32).max(1);
    let scaled_height = ((f64::from(height) * scale).ceil() as u32).max(1);
    let mut scaled = Vec::with_capacity((scaled_width * scaled_height) as usize);
    for y in 0..scaled_height {
        let source_y = nearest_source(y, scaled_height, height);
        for x in 0..scaled_width {
            scaled.push(pixel(nearest_source(x, scaled_width, width), source_y));
        }
    }
    (scaled, scaled_width, scaled_height)
}

fn nearest_source(destination: u32, destination_size: u32, source_size: u32) -> u32 {
    // Skia nearest chooses the preceding pixel on an exact boundary.
    let numerator = (2 * u64::from(destination) + 1) * u64::from(source_size);
    ((numerator - 1) / (2 * u64::from(destination_size))) as u32
}

/// `ColorCutQuantizer(pixels, maxColors, [DEFAULT_FILTER]).quantizedColors`.
fn quantize(pixels: Vec<u32>, max_colors: usize) -> Vec<Swatch> {
    let mut histogram = vec![0u32; HISTOGRAM_SIZE];
    for pixel in pixels {
        histogram[quantize_from_rgb888(pixel) as usize] += 1;
    }
    let mut distinct = 0;
    for (color, count) in histogram.iter_mut().enumerate() {
        if *count > 0 && should_ignore_quantized(color as u32) {
            *count = 0;
        }
        if *count > 0 {
            distinct += 1;
        }
    }
    let mut colors = Vec::with_capacity(distinct);
    for (color, count) in histogram.iter().enumerate() {
        if *count > 0 {
            colors.push(color as u32);
        }
    }
    if colors.len() <= max_colors {
        return colors
            .iter()
            .map(|&color| Swatch {
                rgb: approximate_to_rgb888(color),
                population: histogram[color as usize],
            })
            .collect();
    }
    let mut quantizer = Quantizer { colors, histogram };
    quantizer.quantize_pixels(max_colors)
}

struct Quantizer {
    colors: Vec<u32>,
    histogram: Vec<u32>,
}

#[derive(Debug, Clone)]
struct Vbox {
    lower: usize,
    upper: usize,
    population: u32,
    min_red: u32,
    max_red: u32,
    min_green: u32,
    max_green: u32,
    min_blue: u32,
    max_blue: u32,
}

impl Vbox {
    fn volume(&self) -> i64 {
        i64::from(self.max_red - self.min_red + 1)
            * i64::from(self.max_green - self.min_green + 1)
            * i64::from(self.max_blue - self.min_blue + 1)
    }

    fn can_split(&self) -> bool {
        self.upper - self.lower + 1 > 1
    }

    fn longest_dimension(&self) -> i32 {
        let red = self.max_red as i32 - self.min_red as i32;
        let green = self.max_green as i32 - self.min_green as i32;
        let blue = self.max_blue as i32 - self.min_blue as i32;
        if red >= green && red >= blue {
            COMPONENT_RED
        } else if green >= red && green >= blue {
            COMPONENT_GREEN
        } else {
            COMPONENT_BLUE
        }
    }
}

impl Quantizer {
    fn vbox(&self, lower: usize, upper: usize) -> Vbox {
        let mut vbox = Vbox {
            lower,
            upper,
            population: 0,
            min_red: u32::MAX,
            max_red: 0,
            min_green: u32::MAX,
            max_green: 0,
            min_blue: u32::MAX,
            max_blue: 0,
        };
        self.fit_box(&mut vbox);
        vbox
    }

    fn fit_box(&self, vbox: &mut Vbox) {
        let (mut min_red, mut min_green, mut min_blue) = (u32::MAX, u32::MAX, u32::MAX);
        let (mut max_red, mut max_green, mut max_blue) = (0, 0, 0);
        let mut population = 0;
        for &color in &self.colors[vbox.lower..=vbox.upper] {
            population += self.histogram[color as usize];
            let (red, green, blue) = (
                quantized_red(color),
                quantized_green(color),
                quantized_blue(color),
            );
            max_red = max_red.max(red);
            min_red = min_red.min(red);
            max_green = max_green.max(green);
            min_green = min_green.min(green);
            max_blue = max_blue.max(blue);
            min_blue = min_blue.min(blue);
        }
        vbox.min_red = min_red;
        vbox.max_red = max_red;
        vbox.min_green = min_green;
        vbox.max_green = max_green;
        vbox.min_blue = min_blue;
        vbox.max_blue = max_blue;
        vbox.population = population;
    }

    fn quantize_pixels(&mut self, max_colors: usize) -> Vec<Swatch> {
        let mut queue = VolumeQueue::default();
        let first = self.vbox(0, self.colors.len() - 1);
        queue.offer(first);
        // `splitBoxes`.
        while queue.len() < max_colors {
            match queue.poll() {
                Some(mut vbox) if vbox.can_split() => {
                    let split = self.split_box(&mut vbox);
                    queue.offer(split);
                    queue.offer(vbox);
                }
                _ => break,
            }
        }
        // `generateAverageColors` iterates the heap array in order.
        queue
            .items
            .iter()
            .map(|vbox| self.average_color(vbox))
            .filter(|swatch| !should_ignore_rgb(swatch.rgb))
            .collect()
    }

    fn split_box(&mut self, vbox: &mut Vbox) -> Vbox {
        let split_point = self.find_split_point(vbox);
        let new_box = self.vbox(split_point + 1, vbox.upper);
        vbox.upper = split_point;
        self.fit_box(vbox);
        new_box
    }

    fn find_split_point(&mut self, vbox: &Vbox) -> usize {
        let dimension = vbox.longest_dimension();
        modify_significant_octet(&mut self.colors, dimension, vbox.lower, vbox.upper);
        self.colors[vbox.lower..=vbox.upper].sort_unstable();
        modify_significant_octet(&mut self.colors, dimension, vbox.lower, vbox.upper);
        let midpoint = vbox.population / 2;
        let mut count = 0;
        for index in vbox.lower..=vbox.upper {
            count += self.histogram[self.colors[index] as usize];
            if count >= midpoint {
                return (vbox.upper - 1).min(index);
            }
        }
        vbox.lower
    }

    fn average_color(&self, vbox: &Vbox) -> Swatch {
        let (mut red_sum, mut green_sum, mut blue_sum, mut population) = (0i64, 0i64, 0i64, 0i64);
        for &color in &self.colors[vbox.lower..=vbox.upper] {
            let count = i64::from(self.histogram[color as usize]);
            population += count;
            red_sum += count * i64::from(quantized_red(color));
            green_sum += count * i64::from(quantized_green(color));
            blue_sum += count * i64::from(quantized_blue(color));
        }
        // `(sum.toFloat() / population).roundToInt()` goes through `Math.rint` (half to even).
        let mean = |sum: i64| ((sum as i32 as f32) / (population as i32 as f32)).round_ties_even() as u32;
        Swatch {
            rgb: rgb(
                modify_word_width(mean(red_sum), QUANTIZE_WORD_WIDTH, 8),
                modify_word_width(mean(green_sum), QUANTIZE_WORD_WIDTH, 8),
                modify_word_width(mean(blue_sum), QUANTIZE_WORD_WIDTH, 8),
            ),
            population: population as u32,
        }
    }
}

/// kmpalette's binary heap ordered by `VBOX_COMPARATOR_VOLUME` (largest volume first). The sift
/// rules, and so the order of equal volumes, follow `com.kmpalette.palette.internal.utils.PriorityQueue`.
#[derive(Default)]
struct VolumeQueue {
    items: Vec<Vbox>,
}

impl VolumeQueue {
    fn len(&self) -> usize {
        self.items.len()
    }

    /// `compare(lhs, rhs) = rhs.volume - lhs.volume`.
    fn compare(left: &Vbox, right: &Vbox) -> i64 {
        right.volume() - left.volume()
    }

    fn offer(&mut self, vbox: Vbox) {
        self.items.push(vbox);
        let mut index = self.items.len() - 1;
        while index > 0 {
            let parent = if index.is_multiple_of(2) {
                index / 2 - 1
            } else {
                index / 2
            };
            if Self::compare(&self.items[parent], &self.items[index]) > 0 {
                self.items.swap(parent, index);
                index = parent;
            } else {
                break;
            }
        }
    }

    fn poll(&mut self) -> Option<Vbox> {
        if self.items.is_empty() {
            return None;
        }
        let last = self.items.len() - 1;
        self.items.swap(0, last);
        let head = self.items.pop();
        let size = self.items.len();
        let mut index = 0;
        loop {
            let left = index * 2 + 1;
            if left >= size {
                break;
            }
            let right = left + 1;
            let child = if right >= size || Self::compare(&self.items[left], &self.items[right]) < 0 {
                left
            } else {
                right
            };
            if Self::compare(&self.items[child], &self.items[index]) < 0 {
                self.items.swap(index, child);
                index = child;
            } else {
                break;
            }
        }
        head
    }
}

fn modify_significant_octet(colors: &mut [u32], dimension: i32, lower: usize, upper: usize) {
    match dimension {
        COMPONENT_GREEN => {
            for color in &mut colors[lower..=upper] {
                let value = *color;
                *color = quantized_green(value) << (QUANTIZE_WORD_WIDTH * 2)
                    | quantized_red(value) << QUANTIZE_WORD_WIDTH
                    | quantized_blue(value);
            }
        }
        COMPONENT_BLUE => {
            for color in &mut colors[lower..=upper] {
                let value = *color;
                *color = quantized_blue(value) << (QUANTIZE_WORD_WIDTH * 2)
                    | quantized_green(value) << QUANTIZE_WORD_WIDTH
                    | quantized_red(value);
            }
        }
        _ => {}
    }
}

fn quantize_from_rgb888(color: u32) -> u32 {
    let red = modify_word_width((color >> 16) & 0xFF, 8, QUANTIZE_WORD_WIDTH);
    let green = modify_word_width((color >> 8) & 0xFF, 8, QUANTIZE_WORD_WIDTH);
    let blue = modify_word_width(color & 0xFF, 8, QUANTIZE_WORD_WIDTH);
    red << (QUANTIZE_WORD_WIDTH * 2) | green << QUANTIZE_WORD_WIDTH | blue
}

fn approximate_to_rgb888(color: u32) -> u32 {
    rgb(
        modify_word_width(quantized_red(color), QUANTIZE_WORD_WIDTH, 8),
        modify_word_width(quantized_green(color), QUANTIZE_WORD_WIDTH, 8),
        modify_word_width(quantized_blue(color), QUANTIZE_WORD_WIDTH, 8),
    )
}

fn quantized_red(color: u32) -> u32 {
    (color >> (QUANTIZE_WORD_WIDTH * 2)) & QUANTIZE_WORD_MASK
}

fn quantized_green(color: u32) -> u32 {
    (color >> QUANTIZE_WORD_WIDTH) & QUANTIZE_WORD_MASK
}

fn quantized_blue(color: u32) -> u32 {
    color & QUANTIZE_WORD_MASK
}

fn modify_word_width(value: u32, current: u32, target: u32) -> u32 {
    let shifted = if target > current {
        value << (target - current)
    } else {
        value >> (current - target)
    };
    shifted & ((1 << target) - 1)
}

fn rgb(red: u32, green: u32, blue: u32) -> u32 {
    0xFF00_0000 | red << 16 | green << 8 | blue
}

fn should_ignore_quantized(color: u32) -> bool {
    should_ignore_rgb(approximate_to_rgb888(color))
}

/// `Palette.DEFAULT_FILTER`: rejects black (L ≤ 0.05), white (L ≥ 0.95) and the red "I" line
/// (10° ≤ H ≤ 37° with S ≤ 0.82).
fn should_ignore_rgb(color: u32) -> bool {
    let [hue, saturation, lightness] = color_to_hsl(color);
    let black = lightness <= 0.05;
    let white = lightness >= 0.95;
    let near_red_line = (10.0..=37.0).contains(&hue) && saturation <= 0.82;
    white || black || near_red_line
}

/// `ColorUtils.convertRGBToHSL`.
fn color_to_hsl(color: u32) -> [f32; 3] {
    let red = ((color >> 16) & 0xFF) as f32 / 255.0;
    let green = ((color >> 8) & 0xFF) as f32 / 255.0;
    let blue = (color & 0xFF) as f32 / 255.0;
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    let lightness = (max + min) / 2.0;
    let achromatic = max == min;
    let mut hue = if achromatic {
        0.0
    } else if max == red {
        ((green - blue) / delta) % 6.0
    } else if max == green {
        (blue - red) / delta + 2.0
    } else {
        (red - green) / delta + 4.0
    };
    let saturation = if achromatic {
        0.0
    } else {
        delta / (1.0 - (2.0 * lightness - 1.0).abs())
    };
    hue = (hue * 60.0) % 360.0;
    if hue < 0.0 {
        hue += 360.0;
    }
    [
        hue.clamp(0.0, 360.0),
        saturation.clamp(0.0, 1.0),
        lightness.clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(color: u32, count: usize) -> Vec<u32> {
        vec![color; count]
    }

    #[test]
    fn a_solid_image_is_its_own_dominant_colour_rounded_to_rgb555() {
        // 0x3366CC → RGB555 (6, 12, 25) → 0x3060C8.
        let pixels = solid(0xFF33_66CC, 64 * 64);
        assert_eq!(dominant_color(&pixels, 64, 64), Some(0xFF30_60C8));
    }

    #[test]
    fn black_white_and_red_line_colours_are_filtered_out() {
        assert_eq!(dominant_color(&solid(0xFF00_0000, 100), 10, 10), None);
        assert_eq!(dominant_color(&solid(0xFFFF_FFFF, 100), 10, 10), None);
        // A desaturated orange-brown (H ≈ 25°, S ≈ 0.4) sits on the red "I" line.
        assert_eq!(dominant_color(&solid(0xFF8C_6A50, 100), 10, 10), None);
    }

    #[test]
    fn the_most_populated_swatch_wins() {
        let mut pixels = solid(0xFF20_40C0, 70);
        pixels.extend(solid(0xFF30_C040, 30));
        assert_eq!(dominant_color(&pixels, 10, 10), Some(0xFF20_40C0));
    }

    #[test]
    fn many_colours_are_median_cut_into_at_most_sixteen_boxes() {
        let mut pixels = Vec::new();
        for index in 0..400u32 {
            let red = (index * 37) % 200 + 30;
            let green = (index * 91) % 200 + 30;
            let blue = (index * 53) % 200 + 30;
            pixels.push(0xFF00_0000 | red << 16 | green << 8 | blue);
        }
        let swatches = quantize(pixels.clone(), DEFAULT_MAX_COLORS);
        assert!(swatches.len() <= DEFAULT_MAX_COLORS);
        assert!(!swatches.is_empty());
        assert!(swatches.iter().map(|swatch| swatch.population).sum::<u32>() <= 400);
        assert!(dominant_color(&pixels, 20, 20).is_some());
    }

    #[test]
    fn artwork_sample_uses_skia_boundaries_and_rgb555_before_filtering() {
        // At x=2, (2.5 × 1920 / 150) is exactly 32. The previous pixel wins.
        assert_eq!(nearest_source(2, 150, 1920), 31);
        assert_eq!(nearest_source(3, 150, 1920), 44);
        assert_eq!(nearest_source(3, 84, 1080), 44);
        let mut sample = [35, 27, 11, 255].repeat(150 * 84);
        sample[..4].copy_from_slice(&[255, 255, 255, 255]);
        let swatch = artwork_dominant_swatch(&sample).unwrap();
        assert_eq!(swatch, 0xFF20_1808);
        assert_eq!(dominant_backdrop_blend(swatch, 0xFF0D_0D0D), 0xFF15_120B);
        assert_eq!(artwork_dominant_swatch(&[0, 0, 0, 0]), None);
        assert_eq!(artwork_dominant_swatch(&[200, 100, 40, 255]), None);
        assert_eq!(artwork_dominant_swatch(&[128, 128, 128, 255]), Some(0xFF80_8080));
    }

    #[test]
    fn large_images_are_resampled_to_the_palette_area() {
        let (scaled, width, height) = scale_to_area(|_, _| 0xFF11_2233, 1920, 1080, DEFAULT_RESIZE_AREA);
        // s = sqrt(12544 / 2073600) ≈ 0.07778 → ceil(149.3) × ceil(84.0) in IEEE doubles.
        assert_eq!((width, height), (150, 84));
        assert_eq!(scaled.len(), 150 * 84);
        let (kept, width, height) = scale_to_area(|_, _| 1, 10, 10, DEFAULT_RESIZE_AREA);
        assert_eq!((kept.len(), width, height), (100, 10, 10));
    }

    #[test]
    fn the_blend_moves_forty_two_percent_towards_the_dominant_colour() {
        // Background #020404, dominant #C83C14 → 0.42 of the way per channel.
        assert_eq!(dominant_backdrop_blend(0xFFC8_3C14, 0xFF02_0404), 0xFF55_1C0B);
    }

    #[test]
    fn equal_volumes_keep_the_kmpalette_heap_order() {
        let mut queue = VolumeQueue::default();
        let quantizer = Quantizer {
            colors: vec![0, 1, 2, 3],
            histogram: vec![1; 4],
        };
        for index in 0..4 {
            queue.offer(quantizer.vbox(index, index));
        }
        let order: Vec<usize> = std::iter::from_fn(|| queue.poll())
            .map(|vbox| vbox.lower)
            .collect();
        assert_eq!(order, vec![0, 3, 2, 1]);
    }
}
