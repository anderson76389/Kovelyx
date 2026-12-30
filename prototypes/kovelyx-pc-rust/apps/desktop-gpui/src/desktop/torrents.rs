//! What a torrent does while it opens and while the player waits for it (`on_p2p_state`,
//! `p2p-rebuffer`), and the cache of torrents in the settings.
use super::*;
use crate::locale_format::{Arg, text};
use gpui::{App, Div, ParentElement, Styled, div, px, rgb, rgba};
use nuvio_engines::p2p::{P2pStreamingState as State, format_p2p_megabytes, format_p2p_speed};
use services::engine::Activity;

/// What the pages and the player show of it.
#[derive(Default)]
pub(crate) struct Torrents {
    pub(super) now: Activity,
    /// The user does not want its numbers.
    hidden: bool,
    /// How much the last clearing let go of, or that it failed.
    pub(super) cleared: Option<Option<u64>>,
}

impl Player {
    /// Follows the torrents of the open profile.
    pub(super) fn follow_torrents(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        a.torrents = Torrents::default();
        let Some(data) = &a.data else { return };
        let mut told = data.engines.torrents.subscribe();
        let opening = Arc::downgrade(&data.db);
        cx.spawn(async move |this, cx| {
            while told.changed().await.is_ok() {
                let now = told.borrow_and_update().clone();
                let there = this.update(cx, |v, cx| {
                    let Some(a) = v.desktop.as_mut() else { return false };
                    let same = |data: &&Data| opening.ptr_eq(&Arc::downgrade(&data.db));
                    let Some(data) = a.data.as_ref().filter(same) else {
                        return false;
                    };
                    if a.torrents.now.state == State::Idle && now.state != State::Idle {
                        a.torrents.hidden = data.hides_torrent_stats();
                    }
                    a.torrents.now = now;
                    cx.notify();
                    true
                });
                if !there.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// `handleClearCache`.
    pub(super) fn clear_torrent_cache(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let busy = a.torrents.now.cache.is_clearing || a.torrents.now.state != State::Idle;
        let Some(data) = a.data.clone().filter(|_| !busy) else {
            return;
        };
        a.torrents.cleared = None;
        let clearing = rt().spawn(async move { data.clear_torrent_cache().await });
        cx.spawn(async move |this, cx| {
            let cleared = clearing.await.ok().and_then(Result::ok);
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut() {
                    a.torrents.cleared = Some(cleared);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `p2pRebufferMessage` and its bar, under the indicator.
    pub(crate) fn rebuffering(&self) -> Option<(String, f32)> {
        let torrents = &self.desktop.as_ref()?.torrents;
        let playback = &self.output.playback;
        let State::Streaming {
            download_speed,
            peers,
            seeds,
            ..
        } = &torrents.now.state
        else {
            return None;
        };
        if torrents.hidden {
            return None;
        }
        let ahead = (playback.buffered_position_ms - playback.position_ms).max(0) / 1_000;
        // These words are the same in every language in the release too.
        let said = format!(
            "{ahead}s buffered · {seeds} seeds · {peers} peers · {}",
            format_p2p_speed(*download_speed)
        );
        Some((said, (ahead as f32 / 10.).clamp(0., 1.)))
    }
}

pub(super) fn from_whom(seeds: u32, peers: u32, cx: &App) -> String {
    let count = |count: u32| Arg::Number(i32::try_from(count).unwrap_or(i32::MAX));
    let key = "player_torrent_peer_info";
    text(cx, key, "%1$d seeds · %2$d peers", &[count(seeds), count(peers)])
}

/// What is said while it opens, and how far that is, once its route is there. `playback` is the
/// player's, when there is one.
pub(super) fn opening(
    a: &Desktop,
    playback: Option<&nuvio_core::PlayerPlaybackSnapshot>,
    cx: &App,
) -> Option<(Option<String>, Option<f32>)> {
    let hidden = a.torrents.hidden;
    match &a.torrents.now.state {
        State::Connecting {
            phase,
            download_speed,
            peers,
            seeds,
            ..
        } => {
            let (key, english) = match phase.as_str() {
                "add_magnet" => ("player_torrent_fetching_metadata", "Fetching torrent metadata…"),
                "prepare_stream" => ("player_torrent_preparing_stream", "Preparing torrent stream…"),
                _ => ("player_torrent_starting_engine", "Starting P2P engine…"),
            };
            let phase = crate::locale::tr(cx, key, english).to_owned();
            if hidden {
                return Some((Some(phase), None));
            }
            let (from, speed) = (from_whom(*seeds, *peers, cx), format_p2p_speed(*download_speed));
            let key = "player_torrent_connecting_status";
            let parts = [Arg::Text(&phase), Arg::Text(&from), Arg::Text(&speed)];
            Some((Some(text(cx, key, "%1$s · %2$s · %3$s", &parts)), None))
        }
        State::Streaming {
            download_speed,
            peers,
            seeds,
            downloaded_bytes,
            delivered_bytes,
            ..
        } => {
            let ahead = playback.map_or(0, |playback| playback.buffered_position_ms - playback.position_ms);
            let progress = progress(ahead, *downloaded_bytes, *delivered_bytes);
            let said = (!hidden).then(|| {
                let there = format_p2p_megabytes((*downloaded_bytes).max(*delivered_bytes));
                let (from, speed) = (from_whom(*seeds, *peers, cx), format_p2p_speed(*download_speed));
                let parts = [Arg::Text(&there), Arg::Text(&from), Arg::Text(&speed)];
                let key = "player_torrent_loading_status";
                text(cx, key, "%1$s downloaded · %2$s · %3$s", &parts)
            });
            Some((said, Some(progress)))
        }
        State::Idle | State::Error { .. } => None,
    }
}

/// `p2pInitialLoadingProgress`.
fn progress(ahead_ms: i64, downloaded: u64, delivered: u64) -> f32 {
    const HALF: f64 = 5_242_880.;
    let part = |bytes: u64| (bytes as f64 / (bytes as f64 + HALF)) as f32;
    let engine = part(downloaded) * 0.45 + part(delivered) * 0.3;
    let player = if ahead_ms > 0 {
        0.75 + (ahead_ms as f32 / 10_000.).clamp(0., 1.) * 0.2
    } else {
        0.
    };
    engine.max(player).clamp(0., 0.95)
}

/// A bar this wide, filled as far as `share`.
pub(crate) fn bar(width: f32, height: f32, share: f32, ink: gpui::Rgba) -> Div {
    let fill = div().h_full().w(px(width * share)).rounded(px(2.)).bg(ink);
    div()
        .w(px(width))
        .h(px(height))
        .rounded(px(2.))
        .overflow_hidden()
        .bg(rgba(0xffffff33))
        .child(fill)
}

/// `p2p-rebuffer`, a little under the middle.
pub(crate) fn rebuffer_note((said, share): (String, f32)) -> Div {
    let words = div()
        .text_size(px(12.))
        .line_height(px(16.))
        .whitespace_nowrap()
        .text_color(rgba(0xffffffc7))
        .child(said);
    div()
        .absolute()
        .inset_0()
        .pt(px(58.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(words)
        .child(bar(200., 3., share, rgb(0xd9d9d9)))
}

/// `formatBytes`.
pub(super) fn size(bytes: u64) -> String {
    const MIB: f64 = 1_048_576.;
    let mib = bytes as f64 / MIB;
    if mib >= 1024. {
        format!("{:.1} GB", mib / 1024.)
    } else {
        format!("{mib:.1} MB")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_never_looks_finished() {
        assert_eq!(progress(0, 0, 0), 0.);
        assert!((progress(0, 5_242_880, 0) - 0.225).abs() < 0.001);
        assert!((progress(5_000, 0, 0) - 0.85).abs() < 0.001);
        assert_eq!(progress(60_000, u64::MAX, u64::MAX), 0.95);
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(size(0), "0.0 MB");
        assert_eq!(size(1_572_864), "1.5 MB");
        assert_eq!(size(2_684_354_560), "2.5 GB");
    }
}
