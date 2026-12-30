//! What follows when a source does not play (`source_fallback.rs`). Its link is asked for again when
//! it may have run out, a broken Usenet release gives way to the next one, an automatic start goes
//! on to its next match, and only then the player says why.
use super::*;
use crate::{locale, locale_format::message, services::usenet::After};
use nuvio_core::{streams::has_likely_expiring_playback_credentials, ui_text::marker_with};
use nuvio_engines::p2p::P2pStreamingState;
use nuvio_player::mpv_errors::{PlaybackErrorTexts, mpv_end_file_error_message};
use std::sync::atomic::{AtomicU64, Ordering};

/// The link a source was opened with. An engine's and a media server's are not kept here.
#[derive(Clone)]
pub(super) struct Opened {
    pub(super) url: String,
    /// It was kept from the last time.
    pub(super) kept: bool,
}

#[derive(Default)]
pub(crate) struct Trouble {
    /// Something else is looked for, and nothing is said meanwhile.
    looking: Option<u64>,
    /// The video whose link was asked for again. That is done once, until something plays.
    asked_again: Option<String>,
    /// Said in the place of the player's own words.
    said: Option<String>,
    /// The source did not start within these seconds, and there is no other. A picture that comes
    /// after all takes the words away.
    pub(super) late: Option<u64>,
}
impl Trouble {
    /// The player goes on to something else, or is left.
    pub(crate) fn over(&mut self) {
        (self.looking, self.said, self.late) = (None, None, None);
    }
}

enum Found {
    Row(Box<StreamItem>),
    Said(String),
    Nothing,
}

impl Player {
    /// Looks at what the player says. Returns whether something else is tried.
    pub(crate) fn observe_failure(&mut self, cx: &mut Context<Self>) -> bool {
        let plays = self.output.picture().is_some() && self.output.error.is_none();
        let Some(a) = self.desktop.as_mut() else {
            return false;
        };
        if plays {
            a.trouble.asked_again = None;
        }
        if self.output.error.is_none() || self.output.broken.is_none() {
            return false;
        }
        a.trouble.looking.is_some()
            || self.ask_server_transcode(cx)
            || self.ask_next_release(cx)
            || self.ask_for_another_link(cx)
    }

    fn ask_server_transcode(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((meta, video, _)) = self.playback_route() else {
            return false;
        };
        let (meta, video) = (meta.clone(), video.to_owned());
        let at = self.broke_at();
        let a = self.app();
        let Some(server) = a.active.as_ref().and_then(|active| active.server.as_ref()) else {
            return false;
        };
        let Some(row) = a
            .stream_page
            .playing
            .clone()
            .filter(services::media_servers::Access::recognizes)
        else {
            return false;
        };
        if !server.can_transcode {
            return false;
        }
        if self.put_first(&row) {
            self.start_auto_stream(None, true, cx);
        } else {
            let active = self.app().active.take();
            self.end_playback(cx);
            if let Some(active) = active {
                self.app().let_go(active);
            }
            self.play_row_internal(
                meta,
                video,
                row,
                (at, true),
                streams::Attempt {
                    automatic: false,
                    transcode: true,
                },
                cx,
            );
        }
        true
    }

    /// The first picture was there, so it goes on from where it was.
    fn broke_at(&self) -> Option<i64> {
        let started = self.output.picture().is_some() || self.output.playback.has_played;
        started.then(|| self.output.playback.reached_ms().max(0))
    }

    /// `tryRefreshExpiredLinkAfterError`.
    fn ask_for_another_link(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((meta, video, _)) = self.playback_route() else {
            return false;
        };
        let (meta, video) = (meta.clone(), video.to_owned());
        let a = self.app();
        let (Some(data), Some(row), Some(opened)) = (
            a.data.clone(),
            a.stream_page.playing.clone(),
            a.stream_page.opened.clone(),
        ) else {
            return false;
        };
        let may_have_run_out = opened.kept || has_likely_expiring_playback_credentials(&opened.url);
        if !may_have_run_out || a.trouble.asked_again.as_deref() == Some(video.as_str()) {
            return false;
        }
        a.trouble.asked_again = Some(video.clone());
        data.forget_link(&meta, &video);
        let (title, asked) = (meta.clone(), video.clone());
        let found = async move {
            match data.fresh_link(&title, &asked, &row, &opened.url).await {
                Some(row) => Found::Row(Box::new(row)),
                None => Found::Nothing,
            }
        };
        self.look_elsewhere(meta, video, found, cx);
        true
    }

    /// `usenet_after_error`.
    fn ask_next_release(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((meta, video, _)) = self.playback_route() else {
            return false;
        };
        let (meta, video) = (meta.clone(), video.to_owned());
        let a = self.app();
        let url = a.active.as_ref().and_then(|active| active.usenet.as_ref());
        let url = url.map(|lease| lease.url.clone());
        let (Some(data), Some(row), Some(url)) = (a.data.clone(), a.stream_page.playing.clone(), url) else {
            return false;
        };
        let episode = meta.videos.iter().find(|episode| episode.id == video);
        let numbers = (
            episode.and_then(|episode| episode.season),
            episode.and_then(|episode| episode.episode),
        );
        let found = async move {
            match data.next_usenet(&row, &url, numbers).await {
                After::Next => Found::Row(Box::new(row)),
                After::Over(why) => Found::Said(why),
                After::Nothing => Found::Nothing,
            }
        };
        self.look_elsewhere(meta, video, found, cx);
        true
    }

    fn look_elsewhere(
        &mut self,
        meta: Arc<MetaDetails>,
        video: String,
        found: impl Future<Output = Found> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
        self.app().trouble.looking = Some(ticket);
        let at = self.broke_at();
        let found = rt().spawn(found);
        cx.spawn(async move |this, cx| {
            let found = found.await.unwrap_or(Found::Nothing);
            let _ = this.update(cx, |v, cx| {
                // The user went on without it.
                let Some(a) = v.desktop.as_mut().filter(|a| a.trouble.looking == Some(ticket)) else {
                    return;
                };
                a.trouble.looking = None;
                match found {
                    Found::Row(row) if v.put_first(&row) => v.attempt_auto_stream(None, cx),
                    Found::Row(row) => v.play_row_at(meta, video, *row, at, cx),
                    Found::Said(why) => {
                        v.clear_auto_stream();
                        v.app().trouble.said = Some(why);
                    }
                    Found::Nothing => v.observe_auto_stream(cx),
                }
                v.forget_failed_link();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `removeFailedStreamFromCache`: a link that does not play is not opened again the next time.
    pub(crate) fn forget_failed_link(&mut self) {
        let late = self.desktop.as_ref().is_some_and(|a| a.trouble.late.is_some());
        if self.output.error.is_none() && !late {
            return;
        }
        let Some((meta, video, _)) = self.playback_route() else {
            return;
        };
        let (meta, video) = (meta.clone(), video.to_owned());
        let a = self.app();
        if let (Some(data), Some(opened)) = (&a.data, &a.stream_page.opened)
            && let Some(kept) = data.last_link(&meta, &video)
            && kept.direct_playback_url() == Some(&opened.url)
        {
            data.forget_link(&meta, &video);
        }
    }

    /// Why the source does not play, once nothing else is tried.
    pub(crate) fn failure(&self, cx: &gpui::App) -> Option<String> {
        let a = self.desktop.as_ref();
        if a.is_some_and(|a| a.trouble.looking.is_some()) {
            return None;
        }
        if let Some(a) = a
            && a.active.as_ref().is_some_and(|active| active._torrent.is_some())
            && let P2pStreamingState::Error { message: why } = &a.torrents.now.state
        {
            let unknown = locale::resource(cx, "p2p_error_unknown", "");
            let why = message(cx, why);
            let why = if why.trim().is_empty() { unknown } else { &why };
            return Some(message(cx, &marker_with("player_error_torrent", &[why])));
        }
        if self.output.error.is_none()
            && self.output.picture().is_none()
            && let Some(seconds) = a.and_then(|a| a.trouble.late)
        {
            let seconds = seconds.to_string();
            let why = marker_with("player_error_source_startup_timeout", &[&seconds]);
            return Some(message(cx, &why));
        }
        let error = self.output.error?;
        let said = a.and_then(|a| a.trouble.said.clone());
        let said = said.or_else(|| {
            let broken = self.output.broken.as_deref()?;
            let text = |key: &str| Some(locale::resource(cx, key, "").to_owned());
            let texts = PlaybackErrorTexts::from_lookup(text);
            Some(mpv_end_file_error_message(
                broken.code,
                broken.log.as_deref(),
                &texts,
            ))
        });
        let said = said.unwrap_or_else(|| error.to_owned());
        // It is one paragraph there.
        Some(said.split_whitespace().collect::<Vec<_>>().join(" "))
    }
}
