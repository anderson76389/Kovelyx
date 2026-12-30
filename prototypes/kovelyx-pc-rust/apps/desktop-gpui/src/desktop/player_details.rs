//! What the player says about the video itself: the content warnings as it starts (`parentalGuide`)
//! and the details of the stream (`streamInfoModal`, `stream_info.rs`).
use super::*;
use crate::hud::Ink;
use gpui::{Div, FontWeight, ObjectFit, div, linear_color_stop, linear_gradient, px, rgb, rgba};
use nuvio_metadata::parental_guide::ParentalWarning;
use nuvio_trackers::WatchProgressPlaybackSession;

const FADE: Duration = Duration::from_millis(300);
const LINE: Duration = Duration::from_millis(400);
const ROW: Duration = Duration::from_millis(200);
/// `slice(0, 5)`.
const MOST: usize = 5;

/// The warnings of what plays. They come and go once, after the opening screen.
#[derive(Default)]
pub(super) struct Guide {
    warnings: Vec<ParentalWarning>,
    since: std::cell::Cell<Option<Instant>>,
    _request: Option<Request>,
}

struct Request(tokio::task::AbortHandle);
impl Drop for Request {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How much of the box, of its line and of each row shows, or `None` once it is over
/// (`runParentalGuideAnimation`).
fn shown(at: Duration, rows: usize) -> Option<(f32, f32, Vec<f32>)> {
    let ms = Duration::from_millis;
    let part = |from: Duration, length: Duration| {
        let gone = at.saturating_sub(from).as_secs_f32();
        (gone / length.as_secs_f32()).clamp(0., 1.)
    };
    let step = |count: usize, each: u64| ms(each * count as u64);
    let listed = ms(700) + step(rows, 280);
    let leaving = listed + ms(5_000);
    let folding = leaving + step(rows, 210) + ms(100);
    let fading = folding + ms(500);
    if at >= fading + FADE {
        return None;
    }
    let rows = (0..rows).map(|row| {
        let comes = part(ms(700 + 80) + step(row, 280), ROW);
        // The last one goes first.
        let goes = part(leaving + ms(60) + step(rows - 1 - row, 210), ROW);
        motion::ease_out(comes) - goes
    });
    let rows = rows.map(|row| row.max(0.)).collect();
    let line = motion::ease_out(part(ms(300), LINE)) - motion::ease_out(part(folding, LINE));
    Some((part(Duration::ZERO, FADE) - part(fading, FADE), line, rows))
}

/// A warning in the interface's language. The guide comes with the English names.
fn name(english: &str, cx: &gpui::App) -> String {
    let key = match english {
        "Nudity" => "parental_nudity",
        "Violence" => "parental_violence",
        "Profanity" => "parental_profanity",
        "Alcohol/Drugs" => "parental_alcohol",
        "Frightening" => "parental_frightening",
        "Severe" => "parental_severity_severe",
        "Moderate" => "parental_severity_moderate",
        "Mild" => "parental_severity_mild",
        _ => return english.to_owned(),
    };
    crate::locale::resource(cx, key, "").to_owned()
}

impl Player {
    /// Asks what the title is to be warned of.
    pub(super) fn find_warnings(&mut self, playing: &WatchProgressPlaybackSession, cx: &mut Context<Self>) {
        let wanted = self.interface.content_warnings;
        let a = self.app();
        a.playback_navigation.guide = Guide::default();
        // Tests have no server for it.
        if !wanted || cfg!(test) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        let playing = playing.clone();
        let work = rt().spawn(async move { data.tracking().content_warnings(&playing).await });
        self.app().playback_navigation.guide._request = Some(Request(work.abort_handle()));
        let ours = work.id();
        cx.spawn(async move |this, cx| {
            let Ok(warnings) = work.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let guide = &mut a.playback_navigation.guide;
                // Something else may have been opened since.
                if guide
                    ._request
                    .as_ref()
                    .is_some_and(|request| request.0.id() == ours)
                {
                    guide.warnings = warnings;
                    guide.warnings.truncate(MOST);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// `parentalGuide`, at the top left.
    pub(crate) fn content_warnings(&self, left: f32, top: f32, cx: &Context<Self>) -> Option<Div> {
        let guide = &self.desktop.as_ref()?.playback_navigation.guide;
        if guide.warnings.is_empty() {
            return None;
        }
        let now = cx.background_executor().now();
        let since = guide.since.get().unwrap_or(now);
        guide.since.set(Some(since));
        let (all, line, rows) = shown(now.saturating_duration_since(since), guide.warnings.len())?;
        let ink = Ink::of(cx);
        let count = rows.len() as f32;
        let height = 18. * count + 2. * (count - 1.);
        let colors = ink
            .gradient
            .first()
            .zip(ink.gradient.last())
            .map(|(first, last)| (*first, *last))
            .unwrap_or((ink.accent, ink.accent));
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .flex()
                .items_start()
                .opacity(all)
                .child(
                    div()
                        .w(px(3.))
                        .h(px(height * line))
                        .rounded(px(1.))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(rgb(colors.0), 0.),
                            linear_color_stop(rgb(colors.1), 1.),
                        )),
                )
                .child(div().flex().flex_col().gap(px(2.)).pl(px(10.)).children(
                    guide.warnings.iter().zip(rows).map(|(warning, shown)| {
                        let part = |text: String, color: u32| {
                            div()
                                .text_size(px(11.))
                                .line_height(px(18.))
                                .text_color(rgba(color))
                                .child(text)
                        };
                        div()
                            .flex()
                            .h(px(18.))
                            .relative()
                            .top(px(2. * (1. - shown)))
                            .opacity(shown)
                            .child(
                                part(name(&warning.label, cx), 0xffffffd9).font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(part("·".into(), 0xffffff66))
                            .child(part(name(&warning.severity, cx), 0xffffff80))
                    }),
                ))
                .children(motion::next_frame(true)),
        )
    }
}

fn resolution(width: i32, height: i32) -> String {
    let label = match width.max(height) {
        3_600.. => "4K",
        2_400.. => "1440p",
        1_800.. => "1080p",
        1_200.. => "720p",
        800.. => "480p",
        _ => return format!("{width} × {height} ({}p)", width.min(height)),
    };
    format!("{width} × {height} ({label})")
}

fn decimal(value: f64, places: i32) -> String {
    let factor = 10f64.powi(places);
    ((value * factor).round() / factor).to_string()
}

fn bitrate(bits: i32) -> String {
    let rate = f64::from(bits);
    if bits >= 1_000_000 {
        format!("{} Mbps", decimal(rate / 1e6, 1))
    } else if bits >= 1_000 {
        format!("{} kbps", (rate / 1e3).round())
    } else {
        format!("{bits} bps")
    }
}

fn channels(count: i32) -> String {
    match count {
        1 => "Mono".into(),
        2 => "Stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        other => format!("{other}ch"),
    }
}

fn language(code: &str) -> Option<String> {
    let code = code.trim();
    let named = nuvio_core::languages::language_label(code).map_or_else(|| code.to_owned(), str::to_owned);
    (!code.is_empty()).then_some(named)
}

/// `.stream-info-row`: a name over each value there is.
/// The lines of this panel have the height of their letters: the web page asks for none.
fn facts(items: Vec<(&'static str, Option<String>)>) -> Option<Div> {
    let items = items.into_iter().filter_map(|(label, value)| {
        let value = value.filter(|value| !value.trim().is_empty())?;
        Some(
            div()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(14.))
                        .text_color(rgba(0xffffff80))
                        .child(label),
                )
                .child(div().truncate().whole(16., 18.7).child(value)),
        )
    });
    let items: Vec<_> = items.collect();
    let any = !items.is_empty();
    any.then(|| {
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(28.))
            .gap_y(px(8.))
            .mt(px(6.))
            .children(items)
    })
}

fn part(title: &str) -> Div {
    div().child(
        div()
            .mb(px(4.))
            .text_size(px(12.))
            .line_height(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgba(0xffffff80))
            .child(title.to_uppercase()),
    )
}

fn quiet(text: String) -> Div {
    div()
        .truncate()
        .whole(14., 16.4)
        .text_color(rgb(0xffffff))
        .opacity(0.7)
        .child(streams::stream_label(text))
}

impl Player {
    /// `rememberStreamInfoSections`: source, video, audio and subtitle.
    pub(crate) fn stream_details(&self, cx: &Context<Self>) -> Div {
        let text = |key, fallback: &'static str| crate::locale::tr(cx, key, fallback);
        let media = &self.output.media;
        let playback = &self.output.playback;
        let row = self
            .desktop
            .as_ref()
            .and_then(|a| Some((a, a.stream_page.playing.as_ref()?)));
        let source = row.map(|(a, row)| {
            let name = row
                .source_name
                .clone()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| row.addon_name.clone());
            let title = row.name.clone().or_else(|| row.title.clone());
            let title = title.filter(|title| !title.trim().is_empty() && *title != name);
            let about = row.description.as_deref().map(str::trim);
            let about = about
                .filter(|about| !about.is_empty())
                .map(|about| about.replace('\n', " · "));
            let logo = row
                .addon_logo
                .clone()
                .filter(|url| !url.trim().is_empty())
                .zip(a.data.as_ref().and_then(|data| data.images.clone()))
                .map(|(url, cache)| {
                    a.artwork
                        .fitted(cache, url, 64, 6., ObjectFit::Contain)
                        .size(px(32.))
                        .flex_none()
                });
            part(text("stream_info_section_source", "SOURCE"))
                .child(
                    div().flex().items_center().gap(px(12.)).children(logo).child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .whole(16., 18.7)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(streams::stream_label(name)),
                            )
                            .children(title.map(quiet)),
                    ),
                )
                .children(about.map(|about| quiet(about).mt(px(2.))))
        });
        let size = media.video_width.zip(media.video_height);
        let video = facts(vec![
            (text("stream_info_codec", "Codec"), media.video_codec.clone()),
            (
                text("stream_info_resolution", "Resolution"),
                size.map(|(width, height)| resolution(width, height)),
            ),
            (
                text("stream_info_frame_rate", "Frame Rate"),
                media
                    .video_frame_rate
                    .map(|rate| format!("{} fps", decimal(f64::from(rate), 3))),
            ),
            (
                text("stream_info_bitrate", "Bitrate"),
                self.output.video_bitrate.map(bitrate),
            ),
        ])
        .filter(|_| media.video_codec.is_some() || size.is_some() || media.video_frame_rate.is_some())
        .map(|facts| part(text("stream_info_section_video", "VIDEO")).child(facts));
        let spoken = playback
            .audio_tracks
            .iter()
            .find(|track| track.selected)
            .and_then(|track| language(&track.language));
        let sound = facts(vec![
            (text("stream_info_codec", "Codec"), media.audio_codec.clone()),
            (
                text("stream_info_channels", "Channels"),
                media.audio_channels.map(channels),
            ),
            (
                text("stream_info_sample_rate", "Sample Rate"),
                media
                    .audio_sample_rate
                    .map(|rate| format!("{} kHz", decimal(f64::from(rate) / 1_000., 1))),
            ),
            (text("stream_info_language", "Language"), spoken),
        ])
        .map(|facts| part(text("stream_info_section_audio", "AUDIO")).child(facts));
        let panel = self.subtitle_panel();
        let track = playback.subtitle_tracks.iter().find(|track| track.selected);
        let subtitle = panel
            .selected_addon
            .as_ref()
            .map(|(name, code)| {
                let from = text("stream_info_subtitle_source_addon", "Addon");
                (Some(name.clone()), language(code), from)
            })
            .or_else(|| {
                let track = track?;
                let from = text("stream_info_subtitle_source_embedded", "Embedded");
                Some((Some(track.label.clone()), language(&track.language), from))
            })
            .and_then(|(name, language, from)| {
                facts(vec![
                    (text("stream_info_name", "Name"), name),
                    (text("stream_info_language", "Language"), language),
                    (text("stream_info_source", "Source"), Some(from.to_owned())),
                ])
            })
            .map(|facts| part(text("stream_info_section_subtitle", "SUBTITLE")).child(facts));
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .text_color(rgb(0xffffff))
            .children(source)
            .children(video)
            .children(sound)
            .children(subtitle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_in_the_release() {
        assert_eq!(resolution(3_840, 2_160), "3840 × 2160 (4K)");
        assert_eq!(resolution(1_920, 1_080), "1920 × 1080 (1080p)");
        assert_eq!(resolution(720, 576), "720 × 576 (576p)");
        assert_eq!(
            [1_500_000, 48_000, 900].map(bitrate),
            ["1.5 Mbps", "48 kbps", "900 bps"]
        );
        assert_eq!([1, 2, 6, 8, 4].map(channels), ["Mono", "Stereo", "5.1", "7.1", "4ch"]);
        assert_eq!((decimal(2., 3), decimal(1.25, 1)), ("2".into(), "1.3".into()));
    }

    #[test]
    fn warnings_come_one_by_one_and_leave_from_the_last() {
        let at = |ms| shown(Duration::from_millis(ms), 2);
        let (all, line, rows) = at(0).unwrap();
        assert_eq!((all, line, rows), (0., 0., vec![0., 0.]));
        let (all, line, rows) = at(1_000).unwrap();
        assert!(all == 1. && line == 1. && rows[0] > 0.9 && rows[1] == 0.);
        let (_, line, rows) = at(4_000).unwrap();
        assert_eq!((line, rows), (1., vec![1., 1.]));
        // 700 + 2 × 280 + 5000 is when they start to go.
        let (_, line, rows) = at(6_260 + 60 + 100).unwrap();
        assert!(line == 1. && rows[0] == 1. && rows[1] < 1.);
        assert_eq!(at(6_260 + 420 + 100 + 500 + 300), None);
    }
}
