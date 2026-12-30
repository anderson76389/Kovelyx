//! User-selected local SRT alignment. This does not resolve a stream, fetch
//! captions, update preferences, or participate in automatic source selection.
use crate::{Panel, Player};
use gpui::{Context, PathPromptOptions};
use nuvio_core::PlayerInitConfig;
use nuvio_player::autosync::{Preferences, Status, align_source, charset, parse_subtitle_cues};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAX_SRT_SIZE: u64 = 4 * 1024 * 1024;
static RUNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
const ALIGNED: &str = "Aligned local SRT";
const UNCHANGED: &str = "Local SRT";
const NOT_SRT: &str = "The selected file is not a supported SRT.";

#[derive(Default)]
pub(crate) struct LocalSync {
    pub(crate) media: Option<PathBuf>,
    generation: u64,
    busy: bool,
    waiting: Option<(u64, &'static str)>,
    pub(crate) message: Option<&'static str>,
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(crate) fixture_pick: Option<PathBuf>,
}

impl LocalSync {
    pub(crate) fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.busy = false;
        self.waiting = None;
        self.message = None;
    }
}

fn local_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::path::{Component::Prefix, Prefix as Kind};
        matches!(path.components().next(), Some(Prefix(prefix))
            if matches!(prefix.kind(), Kind::Disk(_) | Kind::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        path.to_str().is_some_and(|s| !s.starts_with("//"))
    }
}

fn extension(path: &Path, one: &str, two: &str) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(one) || ext.eq_ignore_ascii_case(two))
}

pub(crate) fn eligible(cfg: &PlayerInitConfig) -> Option<PathBuf> {
    let path = Path::new(&cfg.source_url);
    (!cfg.deferred_source
        && cfg.header_lines.is_empty()
        && cfg.lavf_options.is_none()
        && local_path(path)
        && extension(path, "mp4", "mkv"))
    .then(|| path.to_owned())
}

fn regular(path: &Path) -> Option<PathBuf> {
    if !local_path(path) {
        return None;
    }
    let file = path.canonicalize().ok()?;
    (local_path(&file) && file.metadata().is_ok_and(|m| m.is_file())).then_some(file)
}

pub(super) struct Prepared {
    pub(super) file: tempfile::NamedTempFile,
    label: &'static str,
}

/// The text of an SRT file, which older ones do not have in UTF-8. Nothing else goes to the decoder.
fn srt(bytes: &[u8]) -> Option<String> {
    let text = charset::decode(bytes, None);
    let text = text.trim_start_matches('\u{feff}');
    let numbered = text.trim_start().starts_with(|c: char| c.is_ascii_digit());
    let is_srt =
        numbered && !text.contains('\0') && !parse_subtitle_cues(text, Some("caption.srt")).is_empty();
    is_srt.then(|| text.to_owned())
}

pub(super) fn prepare(
    media: &Path,
    caption: &Path,
    runtime: &tokio::runtime::Handle,
) -> Result<Prepared, &'static str> {
    let media = regular(media)
        .filter(|path| extension(path, "mp4", "mkv"))
        .and_then(|path| path.to_str().map(str::to_owned))
        .ok_or("Only regular local MP4 or MKV files can be aligned.")?;
    let caption = regular(caption)
        .filter(|path| extension(path, "srt", "srt"))
        .ok_or("Choose a regular local SRT file.")?;
    let file = std::fs::File::open(caption).map_err(|_| "Could not read the selected SRT.")?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_SRT_SIZE)
    {
        return Err("Choose an SRT file smaller than 4 MiB.");
    }
    let mut bytes = Vec::new();
    file.take(MAX_SRT_SIZE + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Could not read the selected SRT.")?;
    let text = (bytes.len() as u64 <= MAX_SRT_SIZE)
        .then(|| srt(&bytes))
        .flatten();
    let text = text.ok_or(NOT_SRT)?;
    let (status, rewritten) = align_source(&media, &[], text.as_bytes(), Preferences::default(), runtime);
    let (contents, label) = match (status, rewritten) {
        (Status::Synced, Some(aligned)) => (aligned, ALIGNED),
        (Status::NotNeeded, _) => (text.as_bytes().to_vec(), UNCHANGED),
        (Status::NoReference, _) => return Err("This video has no usable embedded subtitle timing."),
        (Status::NoFit, _) => return Err("Could not match the selected SRT to this video."),
        _ => return Err("Subtitle alignment did not finish."),
    };
    let mut file = tempfile::Builder::new()
        .prefix("nuvio-aligned-caption-")
        .suffix(".srt")
        .tempfile()
        .map_err(|_| "Could not stage a private subtitle file.")?;
    file.write_all(&contents)
        .and_then(|()| file.flush())
        .map_err(|_| "Could not stage a private subtitle file.")?;
    Ok(Prepared { file, label })
}

impl Player {
    pub(crate) fn pick_local_sync(&mut self, cx: &mut Context<Self>) {
        if self.local_sync.busy
            || self.local_sync.waiting.is_some()
            || self.local_sync.media.is_none()
            || self.commands.is_none()
            || self.output.playback.loading
            || self.output.error.is_some()
            || self.panel != Some(Panel::Subtitles)
        {
            return;
        }
        self.local_sync.cancel();
        let generation = self.local_sync.generation;
        self.local_sync.busy = true;
        self.local_sync.message = Some("Choose an SRT to align…");
        cx.notify();
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        if let Some(path) = self.local_sync.fixture_pick.take() {
            self.complete_local_sync_pick(generation, Some(path), cx);
            return;
        }
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose local SRT".into()),
        });
        cx.spawn(async move |entity, cx| {
            let path = prompt
                .await
                .ok()
                .and_then(Result::ok)
                .flatten()
                .and_then(|mut paths| paths.pop());
            let _ = entity.update(cx, |p, cx| p.complete_local_sync_pick(generation, path, cx));
        })
        .detach();
    }

    fn complete_local_sync_pick(
        &mut self,
        generation: u64,
        caption: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.local_sync.generation {
            return;
        }
        let (Some(media), Some(caption)) = (self.local_sync.media.clone(), caption) else {
            self.local_sync.cancel();
            cx.notify();
            return;
        };
        let Ok(permit) = RUNS.try_acquire() else {
            self.local_sync.cancel();
            self.local_sync.message = Some("Subtitle alignment is busy. Try again shortly.");
            cx.notify();
            return;
        };
        self.local_sync.message = Some("Aligning subtitles…");
        let runtime = super::rt().handle().clone();
        let task = super::rt().spawn_blocking(move || {
            let _permit = permit;
            prepare(&media, &caption, &runtime)
        });
        cx.spawn(async move |entity, cx| {
            let prepared = task.await.unwrap_or(Err("Subtitle alignment did not finish."));
            let _ = entity.update(cx, |p, cx| {
                if p.local_sync.generation != generation {
                    return;
                }
                p.local_sync.busy = false;
                p.local_sync.message =
                    match prepared {
                        Ok(prepared) if p.output.error.is_none() => {
                            let label = prepared.label;
                            match p.commands.as_ref().map(|conn| {
                                conn.attach_local_caption(prepared.file, label.into(), generation)
                            }) {
                                Some(Ok(())) => {
                                    p.local_sync.waiting = Some((generation, label));
                                    Some("Loading locally aligned subtitles…")
                                }
                                Some(Err(error)) => Some(error),
                                None => None,
                            }
                        }
                        Ok(_) => None,
                        Err(error) => Some(error),
                    };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn local_sync_readback(&mut self, result: Option<(u64, bool)>) {
        if let Some((id, label)) = self.local_sync.waiting
            && let Some((result_id, success)) = result
            && id == result_id
        {
            self.local_sync.waiting = None;
            self.local_sync.message = Some(if !success {
                "The player could not load the aligned SRT."
            } else if label == UNCHANGED {
                "Subtitle timing already matches."
            } else {
                "Aligned to embedded subtitle timing."
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caption_file_is_read_in_the_encoding_it_has() {
        let text = "1\r\n00:00:01,000 --> 00:00:02,000\r\nA\u{e7}\u{e3}o e cora\u{e7}\u{e3}o, est\u{e1} l\u{e1}?\r\n\r\n\
                    2\r\n00:00:03,000 --> 00:00:04,000\r\nN\u{e3}o, amanh\u{e3}.\r\n";
        let marked = |bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
            let units = std::iter::once(0xfeff).chain(text.encode_utf16());
            units.flat_map(bytes).collect()
        };
        let files = [
            text.as_bytes().to_vec(),
            [b"\xef\xbb\xbf", text.as_bytes()].concat(),
            marked(u16::to_le_bytes),
            marked(u16::to_be_bytes),
            // Windows-1252, as older programs save it.
            text.chars().map(|c| c as u8).collect(),
        ];
        for file in files {
            assert_eq!(srt(&file).as_deref(), Some(text));
        }
        for other in [
            &b""[..],
            b"\x00\x01\x02",
            b"1\x00 --> 2",
            b"<html>no</html>",
            b"12345",
        ] {
            assert_eq!(srt(other), None);
        }
    }

    #[test]
    fn only_plain_local_video_configs_expose_alignment() {
        let config = |source_url: &str| PlayerInitConfig {
            source_url: source_url.into(),
            ..Default::default()
        };
        #[cfg(not(windows))]
        let local = "/tmp/local.mp4";
        #[cfg(windows)]
        let local = "C:\\local.mp4";
        assert!(eligible(&config(local)).is_some());
        for source in [
            "https://provider.invalid/a.mp4",
            "./a.mp4",
            "file:///tmp/a.mp4",
            "//host/share/a.mp4",
        ] {
            assert!(eligible(&config(source)).is_none());
        }
        let mut protected = config(local);
        protected.lavf_options = Some("protected".into());
        assert!(eligible(&protected).is_none());
        protected.lavf_options = None;
        protected.header_lines.push("Authorization: synthetic".into());
        assert!(eligible(&protected).is_none());
    }
}
