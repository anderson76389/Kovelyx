//! The subtitles of a video. Which one it starts with, what a title remembers of the last choice, the
//! add-ons' own and aligning them to the sound are the release's rules (`nuvio-gpui-tracking`).
use super::Data;
use crate::player::StartSubtitles;
use nuvio_core::{PlayerInitConfig, paths, streams::StreamItem};
use nuvio_gpui_tracking::Playing;
use nuvio_trackers::WatchProgressPlaybackSession;

/// Before the first video: speech models are the computer's, where the release keeps them too.
pub(crate) fn prepare() {
    let folder = dirs::cache_dir().map(|cache| paths::app_dir(&cache, paths::HostOs::current()).join("Cache"));
    if let (Ok(data), Some(cache)) = (super::app_data_root(), folder) {
        nuvio_gpui_tracking::keep_speech_models_in(data, cache);
    }
    // Speech recognition is a library of its own, in a folder beside the app where it is packaged.
    let beside = std::env::current_exe().ok();
    let runtime = beside.and_then(|app| Some(app.parent()?.join("audiosync-runtime")));
    if let Some(runtime) = runtime.filter(|folder| folder.is_dir()) {
        nuvio_player::audiosync::sherpa::configure_runtime_dir(runtime);
    }
}

/// `Name: value`, as libmpv gets them.
fn header(line: &str) -> Option<(String, String)> {
    let (name, value) = line.split_once(':')?;
    Some((name.trim().to_owned(), value.trim().to_owned()))
}

impl Data {
    /// What the player calls once it has a session. Without a title there is nothing to remember and
    /// no add-on to ask, but the languages of the settings still count.
    pub(crate) fn play_subtitles(
        &self,
        config: &PlayerInitConfig,
        title: Option<(&WatchProgressPlaybackSession, &StreamItem)>,
    ) -> StartSubtitles {
        let data = self.clone();
        let source = config.source_url.clone();
        let headers = config.header_lines.iter().filter_map(|line| header(line)).collect();
        let (progress, stream) = title.unzip();
        let (progress, hints) = (
            progress.cloned(),
            stream.map(|stream| stream.behavior_hints.clone()).unwrap_or_default(),
        );
        let subtitles = stream.map(|stream| stream.external_subtitles.clone()).unwrap_or_default();
        Box::new(move |player, delay, changed| {
            data.tracking().play(Playing {
                player,
                source,
                headers,
                progress,
                hints,
                subtitles,
                delay,
                changed,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_lines_become_pairs_again() {
        assert_eq!(
            header("Referer: https://example.invalid/a:b"),
            Some(("Referer".into(), "https://example.invalid/a:b".into()))
        );
        assert_eq!(header("nothing"), None);
    }
}
