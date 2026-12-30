//! Pictures that move (`AnimatedSkiaImage.kt`): GIF and WebP files with more than one frame. A thread
//! for each one decodes its next frames shortly before they are due, so it takes the memory of a few
//! frames however long it is.
use gpui::{App, RenderImage};
use image::{
    AnimationDecoder, Frames, ImageDecoder, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
    metadata::LoopCount,
};
use std::{
    io::Cursor,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// `MaxConcurrentPlayers`. The others keep their first frame until one is out of sight.
pub(super) const PLAYERS: usize = 12;
/// `MaxAnimatedImagePixels`: a larger picture does not move.
const PIXELS: u64 = 1_300_000;
/// One that was not drawn for this long is out of sight, and stops.
pub(super) const AWAY: Duration = Duration::from_millis(900);
/// A player this late goes on from where it is instead of catching up.
const LATE: Duration = Duration::from_millis(250);
const SOON: Duration = Duration::from_millis(8);

/// The frames of a file and how often they are played, when it has any that move.
fn open(file: &Arc<[u8]>) -> Option<(Frames<'static>, Option<u32>)> {
    fn fits(decoder: &impl ImageDecoder) -> bool {
        let (width, height) = decoder.dimensions();
        u64::from(width) * u64::from(height) <= PIXELS
    }
    fn times(count: LoopCount) -> Option<u32> {
        match count {
            LoopCount::Infinite => None,
            LoopCount::Finite(times) => Some(times.get()),
        }
    }
    let read = Cursor::new(file.clone());
    match file.get(..4)? {
        b"GIF8" => {
            let gif = GifDecoder::new(read).ok().filter(fits)?;
            // How often it starts again. Without a word about that it plays once.
            let again = times(gif.loop_count()).map(|again| again + 1);
            let says = file.windows(11).any(|part| part == b"NETSCAPE2.0");
            let times = if says { again } else { Some(1) };
            Some((gif.into_frames(), times))
        }
        b"RIFF" => {
            let webp = WebPDecoder::new(read).ok().filter(fits)?;
            let times = times(webp.loop_count());
            webp.has_animation().then(|| (webp.into_frames(), times))
        }
        _ => None,
    }
}
/// Whether the file has more than one frame. Decodes two of them to know.
pub(super) fn moves(file: &Arc<[u8]>) -> bool {
    open(file).is_some_and(|(frames, _)| frames.take(2).filter(Result::is_ok).count() == 2)
}

struct Frame {
    image: Arc<RenderImage>,
    lasts: Duration,
}
impl Frame {
    fn of(frame: image::Frame, edge: u32) -> Self {
        let (over, under) = frame.delay().numer_denom_ms();
        let lasts = over / under.max(1);
        // `gif` files that ask for no time at all are shown as browsers do.
        let lasts = if lasts <= 10 { 100 } else { lasts };
        let mut image = smaller(frame.into_buffer(), edge);
        for pixel in image.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Self {
            image: Arc::new(RenderImage::new([image::Frame::new(image)])),
            lasts: Duration::from_millis(lasts.into()),
        }
    }
}
fn smaller(image: RgbaImage, edge: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let longest = width.max(height);
    if longest <= edge {
        return image;
    }
    let to = |side: u32| (u64::from(side) * u64::from(edge) / u64::from(longest)).max(1) as u32;
    image::imageops::thumbnail(&image, to(width), to(height))
}

fn play(file: &Arc<[u8]>, edge: u32, out: &mpsc::SyncSender<Frame>) {
    let mut played = 0;
    while let Some((frames, times)) = open(file) {
        let mut some = false;
        for frame in frames.map_while(Result::ok) {
            some = true;
            if out.send(Frame::of(frame, edge)).is_err() {
                return;
            }
        }
        played += 1;
        if !some || times == Some(played) {
            return;
        }
    }
}

pub(super) struct Player {
    frames: mpsc::Receiver<Frame>,
    shown: Option<Arc<RenderImage>>,
    due: Instant,
    /// When it was drawn last.
    seen: Instant,
    /// It played as often as it should, and keeps its last frame.
    over: bool,
}
impl Player {
    pub(super) fn start(file: Arc<[u8]>, edge: u32, now: Instant) -> Option<Self> {
        let (out, frames) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new().name("moving picture".into());
        thread.spawn(move || play(&file, edge, &out)).ok()?;
        Some(Self {
            frames,
            shown: None,
            due: now,
            seen: now,
            over: false,
        })
    }
    /// Moves on to the frame that is due, and lets go of the one before it.
    pub(super) fn advance(&mut self, now: Instant, cx: &mut App) {
        self.seen = now;
        while !self.over && now >= self.due {
            match self.frames.try_recv() {
                Ok(frame) => {
                    let from = if now - self.due > LATE { now } else { self.due };
                    self.due = from + frame.lasts;
                    if let Some(old) = self.shown.replace(frame.image) {
                        // What is being drawn may still show it.
                        cx.defer(move |cx| cx.drop_image(old, None));
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.over = true,
            }
        }
    }
    pub(super) fn shown(&self) -> Option<Arc<RenderImage>> {
        self.shown.clone()
    }
    /// When it has to be drawn again.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        (!self.over).then(|| self.due.max(now + SOON))
    }
    pub(super) fn over(&self) -> bool {
        self.over
    }
    pub(super) fn away(&self, now: Instant) -> bool {
        !self.over && now - self.seen > AWAY
    }
    pub(super) fn drop_frame(self, cx: &mut App) {
        if let Some(shown) = self.shown {
            cx.drop_image(shown, None);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use image::{Delay, codecs::gif::GifEncoder, codecs::gif::Repeat};

    /// Red, green and blue, 40 ms each.
    pub(crate) fn gif(repeat: Option<Repeat>) -> Arc<[u8]> {
        let mut bytes = Vec::new();
        let mut gif = GifEncoder::new(&mut bytes);
        if let Some(repeat) = repeat {
            gif.set_repeat(repeat).unwrap();
        }
        for color in [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]] {
            let image = RgbaImage::from_pixel(20, 10, image::Rgba(color));
            let delay = Delay::from_numer_denom_ms(40, 1);
            gif.encode_frame(image::Frame::from_parts(image, 0, 0, delay))
                .unwrap();
        }
        drop(gif);
        bytes.into()
    }
    fn first_byte(frame: &Frame) -> [u8; 3] {
        let bytes = frame.image.as_bytes(0).unwrap();
        [bytes[0], bytes[1], bytes[2]]
    }

    #[test]
    fn the_frames_of_a_picture_come_one_after_the_other() {
        let file = gif(None);
        assert!(moves(&file));
        let (out, frames) = mpsc::sync_channel(8);
        play(&file, 10, &out);
        drop(out);
        let frames: Vec<_> = frames.iter().collect();
        // Blue first, as they are drawn.
        assert_eq!(
            frames.iter().map(first_byte).collect::<Vec<_>>(),
            [[0, 0, 255], [0, 255, 0], [255, 0, 0]]
        );
        assert!(frames.iter().all(|frame| frame.lasts.as_millis() == 40));
        let size = frames[0].image.size(0);
        assert_eq!((i32::from(size.width), i32::from(size.height)), (10, 5));
    }

    #[test]
    fn a_picture_without_end_goes_on_until_nobody_looks() {
        let file = gif(Some(Repeat::Infinite));
        let (out, frames) = mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || play(&file, 384, &out));
        assert_eq!(frames.iter().take(7).count(), 7);
        drop(frames);
        thread.join().unwrap();
        let still = image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]));
        let mut png = Cursor::new(Vec::new());
        still.write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert!(!moves(&png.into_inner().into()));
    }
}
