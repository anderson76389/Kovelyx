//! Release names in the log (LOG-09): `nuvio-rs.log` shows `release-1a2b3c4d` where a line names a
//! release, so a tester who posts it does not publish what they watch. The code is the same for
//! the same release in every line of a run, and [`release_label`] adds what a report needs: the
//! resolution, the size and where the release came from.
//!
//! The app's logger passes every line above `debug` through [`hide_releases`]. It knows the names
//! given to [`remember_release`] (a release about to be opened), which libmpv, the Usenet engine
//! and error texts repeat in free text, and recognises others by shape: media file names and
//! dotted scene names. The full name is only in the `debug` line that
//! introduces its code (`RUST_LOG=info,nuvio_net=debug`).

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::ops::Range;
use std::sync::{OnceLock, PoisonError, RwLock};

use nuvio_core::streams::StreamItem;
use regex::Regex;

const CODE_PREFIX: &str = "release-";
/// The releases a line is checked for: far more than one run opens.
const MAX_KNOWN: usize = 400;

/// A word of a name, in lowercase, and where it is.
struct Word {
    at: Range<usize>,
    text: String,
}

/// The letters and digits of `text`: dots, spaces, underscores and `%20` separate words alike, so
/// a title and its file name read the same.
fn words(text: &str) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    let mut open = false;
    let mut skip_to = 0;
    for (at, character) in text.char_indices() {
        if at < skip_to {
            continue;
        }
        if character.is_alphanumeric() {
            let end = at + character.len_utf8();
            if !open {
                words.push(Word {
                    at: at..end,
                    text: String::new(),
                });
            }
            if let Some(word) = words.last_mut() {
                word.at.end = end;
                word.text.extend(character.to_lowercase());
            }
            open = true;
        } else {
            open = false;
            let escape = text.as_bytes().get(at + 1..at + 3);
            if character == '%' && escape.is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit)) {
                skip_to = at + 3;
            }
        }
    }
    words
}

/// The extensions of what a release holds. Not `ts`: also a stream segment and a source file.
const FILE_EXTENSIONS: &str =
    "mkv|mp4|m4v|avi|mov|wmv|webm|flv|mpg|mpeg|m2ts|mts|vob|iso|srt|ass|ssa|vtt|sub|sup|nzb|rar|par2|torrent";

struct Patterns {
    extension: Regex,
    episode: Regex,
    quality: Regex,
    technical: Regex,
    path_file: Regex,
    quoted_file: Regex,
    bare_file: Regex,
    path_folder: Regex,
    quoted: Regex,
    run: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let regex = |pattern: &str| Regex::new(pattern).expect("log release pattern");
        // What may stand before an opening quote; a closing one follows a word.
        let opening = r"(?:^|[\s(=:\[,\\])";
        Patterns {
            extension: regex(&format!(r"^(?:{FILE_EXTENSIONS}|ts|part\d{{1,3}}|r\d{{2}})$")),
            episode: regex(r"^s\d{1,2}(?:e\d{1,4})+$"),
            quality: regex(
                r"^(?:\d{3,4}[pi]|x26[45]|webrip|webdl|bluray|bdrip|brrip|remux|bdremux|hdtv|dvdrip|hdrip)$",
            ),
            technical: regex(
                r"^(?:web|dl|rip|hevc|avc|av1|hdr\w*|sdr|dv|uhd|4k|\d+bit|bit|dts|hd|ma|aac|e?ac3|ddp?\w*|flac|atmos|truehd|[gm]i?b|[kmg]bps|multi|dual)$",
            ),
            path_file: regex(&format!(
                r#"(?i)[\\/]([^\\/<>|:*?"\r\n]+?)\.(?:{FILE_EXTENSIONS})\b"#
            )),
            quoted_file: regex(&format!(
                r#"(?i){opening}["'`]([^\\/<>|:*?"\r\n]+?)\.(?:{FILE_EXTENSIONS})\b"#
            )),
            bare_file: regex(&format!(
                r#"(?i)([^\s"'`<>|\\/:*?=,;]+)\.(?:{FILE_EXTENSIONS})\b"#
            )),
            path_folder: regex(r#"[\\/]([^\\/<>|:*?"\r\n]+)[\\/]"#),
            quoted: regex(&format!(r#"{opening}"([^"\r\n]+)""#)),
            run: regex(r#"([^\s"'`<>|\\/:*?={},;]+)"#),
        }
    })
}

/// How many of `words` name the release, without the extensions of its file.
fn named_length(words: &[Word]) -> usize {
    let mut length = words.len();
    while length > 1 && patterns().extension.is_match(&words[length - 1].text) {
        length -= 1;
    }
    length
}

/// Whether the words hold a code: that release is hidden already.
fn has_code(words: &[Word]) -> bool {
    words.windows(2).any(|pair| {
        let code = pair[1].text.as_str();
        pair[0].text == "release"
            && (code == "unnamed" || (code.len() == 8 && code.bytes().all(|byte| byte.is_ascii_hexdigit())))
    })
}

/// The code of the release these words name. Release names are public, so a plain hash could be
/// matched against a list of them: the key is random and lives only in this process.
fn code_of(words: &[Word]) -> String {
    static KEY: OnceLock<RandomState> = OnceLock::new();
    keyed_code(KEY.get_or_init(RandomState::new), words)
}

fn keyed_code(key: &RandomState, words: &[Word]) -> String {
    if words.is_empty() {
        return format!("{CODE_PREFIX}unnamed");
    }
    let name: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
    format!("{CODE_PREFIX}{:08x}", key.hash_one(name) >> 32)
}

/// `release-1a2b3c4d`: what the log shows instead of the release `name`, its file extension aside.
pub fn release_code(name: &str) -> String {
    let words = words(name);
    code_of(&words[..named_length(&words)])
}

/// Whether these words, without a file's extension, are a release name: a title with an episode number, or several
/// words with a resolution, a codec or a source among them.
fn is_release_shaped(words: &[Word]) -> bool {
    let patterns = patterns();
    let titled = words.iter().any(|word| {
        word.text
            .chars()
            .filter(|character| character.is_alphabetic())
            .count()
            >= 2
            && ![&patterns.episode, &patterns.quality, &patterns.technical]
                .iter()
                .any(|pattern| pattern.is_match(&word.text))
    });
    let numbered = words.iter().any(|word| patterns.episode.is_match(&word.text));
    let described = words.iter().any(|word| patterns.quality.is_match(&word.text))
        || words
            .windows(2)
            .any(|pair| pair[0].text == "web" && pair[1].text == "dl");
    titled && ((numbered && words.len() >= 2) || (described && words.len() >= 4))
}

struct Known {
    words: Vec<String>,
    code: String,
    /// The name can be told from ordinary words (not `Stream` or `1080p`), so it is searched for.
    telling: bool,
    /// [`is_release_shaped`]: it is the whole name, and not a title others start with.
    shaped: bool,
}

/// The releases of this run, the oldest first.
#[derive(Default)]
struct Releases(VecDeque<Known>);

static KNOWN: RwLock<Releases> = RwLock::new(Releases(VecDeque::new()));

impl Releases {
    /// Shows `code` for `name` from now on; `false` when it already did.
    fn remember(&mut self, name: &str, code: &str) -> bool {
        let words = words(name);
        let shaped = is_release_shaped(&words[..named_length(&words)]);
        let words: Vec<String> = words[..named_length(&words)]
            .iter()
            .map(|word| word.text.clone())
            .collect();
        if words.is_empty() {
            return false;
        }
        if let Some(at) = self.0.iter().position(|release| release.words == words) {
            if self.0[at].code == code {
                return false;
            }
            // Two releases an addon titles alike: the text now means the one opened last.
            self.0.remove(at);
        }
        if self.0.len() >= MAX_KNOWN {
            self.0.pop_front();
        }
        let any = |test: fn(char) -> bool| words.iter().any(|word| word.contains(test));
        let length: usize = words.iter().map(String::len).sum();
        let telling = any(char::is_alphabetic)
            && match words.len() {
                // A name of random characters.
                1 => length >= 12 && any(char::is_numeric),
                2 => length >= 8 && any(char::is_numeric),
                _ => length >= 8,
            };
        self.0.push_back(Known {
            words,
            code: code.to_owned(),
            telling,
            shaped,
        });
        true
    }

    /// The code of the release these words name.
    fn code(&self, words: &[Word]) -> String {
        let named = |release: &&Known| {
            release.words.len() == words.len()
                && release
                    .words
                    .iter()
                    .zip(words)
                    .all(|(name, word)| *name == word.text)
        };
        self.0
            .iter()
            .find(named)
            .map_or_else(|| code_of(words), |release| release.code.clone())
    }

    /// Replaces the known names in `line`, the longest first: the `shaped` ones or the others.
    fn hide(&self, line: &str, shaped: bool) -> String {
        if self.0.is_empty() {
            return line.to_owned();
        }
        let words = words(line);
        let present: HashSet<&str> = words.iter().map(|word| word.text.as_str()).collect();
        let mut candidates: Vec<&Known> = self
            .0
            .iter()
            .filter(|release| {
                release.telling
                    && release.shaped == shaped
                    && release.words.iter().all(|word| present.contains(word.as_str()))
            })
            .collect();
        candidates.sort_by_key(|release| std::cmp::Reverse(release.words.len()));
        let mut output = String::with_capacity(line.len());
        let (mut copied, mut index) = (0, 0);
        while index < words.len() && !candidates.is_empty() {
            let rest = &words[index..];
            let found = candidates.iter().find(|release| {
                rest.len() >= release.words.len()
                    && rest
                        .iter()
                        .zip(&release.words)
                        .all(|(word, name)| word.text == *name)
            });
            let Some(release) = found else {
                index += 1;
                continue;
            };
            let length = release.words.len();
            output.push_str(&line[copied..rest[0].at.start]);
            output.push_str(&release.code);
            copied = rest[length - 1].at.end;
            index += length;
        }
        output.push_str(&line[copied..]);
        output
    }
}

/// The media file a path or a URL names.
fn file_of(source: &str) -> Option<&str> {
    let path = source.split(['?', '#']).next()?;
    let file = path.rsplit(['/', '\\']).next()?;
    let extension = file.rsplit_once('.')?.1.to_ascii_lowercase();
    FILE_EXTENSIONS
        .split('|')
        .chain(["ts"])
        .any(|known| known == extension)
        .then_some(file)
}

/// Hides a release about to be opened from every later line, whoever writes it, and returns its
/// code: by the names `stream` gives it, by its file's `file_name`, and by the file its `source`
/// (a path or a URL) names.
pub fn remember_release(
    stream: Option<&StreamItem>,
    file_name: Option<&str>,
    source: Option<&str>,
) -> String {
    let names: Vec<&str> = stream
        .map(stream_names)
        .unwrap_or_default()
        .into_iter()
        .chain(file_name.map(str::trim))
        .chain(source.and_then(file_of))
        .filter(|name| !name.is_empty())
        .collect();
    let code = release_code(names.first().copied().unwrap_or_default());
    for name in names {
        let new = KNOWN
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remember(name, &code);
        if new {
            log::debug!("{code} is \"{name}\"");
        }
    }
    code
}

/// The names `stream` gives its release, the one that identifies it best first: its file, a line
/// with a release name (an addon may put the film's title before it), or the first line of its
/// title.
fn stream_names(stream: &StreamItem) -> Vec<&str> {
    let resolve = stream.client_resolve.as_ref();
    let raw = resolve
        .and_then(|resolve| resolve.stream.as_ref())
        .and_then(|stream| stream.raw.as_ref());
    let files = [
        stream.behavior_hints.filename.as_deref(),
        resolve.and_then(|resolve| resolve.filename.as_deref()),
        raw.and_then(|raw| raw.filename.as_deref()),
        resolve.and_then(|resolve| resolve.torrent_name.as_deref()),
        raw.and_then(|raw| raw.torrent_name.as_deref()),
    ];
    fn shaped(text: &Option<String>) -> impl Iterator<Item = &str> {
        text.iter().flat_map(|text| text.lines()).filter(|line| {
            let words = words(line);
            is_release_shaped(&words[..named_length(&words)])
        })
    }
    let mut names: Vec<&str> = files
        .into_iter()
        .flatten()
        .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file))
        .collect();
    names.extend(shaped(&stream.title));
    names.extend(shaped(&stream.description));
    names.extend(stream.title.iter().filter_map(|title| title.lines().next()));
    names.extend(shaped(&stream.name));
    names.iter_mut().for_each(|name| *name = name.trim());
    // An addon may put its own name first: that one stays readable.
    let same = |left: &str, right: &str| {
        words(left)
            .iter()
            .map(|word| &word.text)
            .eq(words(right).iter().map(|word| &word.text))
    };
    let source = stream.source_name.as_deref().unwrap_or_default();
    names.retain(|name| !name.is_empty() && !same(name, &stream.addon_name) && !same(name, source));
    names
}

fn resolution(text: &str) -> Option<&'static str> {
    words(text).iter().find_map(|word| match word.text.as_str() {
        "2160p" | "4k" | "uhd" => Some("2160p"),
        "1440p" => Some("1440p"),
        "1080p" | "1080i" => Some("1080p"),
        "720p" => Some("720p"),
        "576p" => Some("576p"),
        "480p" => Some("480p"),
        _ => None,
    })
}

/// How a log line names the release of `stream`: its code, what is known of it, and the addon,
/// indexer group or kind of media server it came from.
pub fn release_label(stream: &StreamItem) -> String {
    let mut label = format!("release={}", remember_release(Some(stream), None, None));
    let names = stream_names(stream);
    if let Some(resolution) = names
        .iter()
        .copied()
        .chain(stream.name.as_deref())
        .chain(stream.title.as_deref())
        .chain(stream.description.as_deref())
        .find_map(resolution)
    {
        label.push_str(&format!(" resolution={resolution}"));
    }
    if let Some(size) = stream.behavior_hints.video_size.filter(|size| *size > 0) {
        label.push_str(&format!(" size={size}"));
    }
    // A media server's group is `<provider> · <the name its owner gave it>`.
    let source = if stream.addon_id.starts_with("server:") {
        stream.addon_name.split(" · ").next().unwrap_or_default()
    } else {
        stream.addon_name.as_str()
    };
    label.push_str(&format!(" from=\"{source}\""));
    label
}

/// Replaces what `pattern` captures by its code when `applies` says it names a release. The text
/// around it, its brackets and its file extension stay.
fn hide_captured(line: &str, pattern: &Regex, known: &Releases, applies: impl Fn(&[Word]) -> bool) -> String {
    let mut output = String::with_capacity(line.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(name) = pattern.captures_at(line, from).and_then(|found| found.get(1)) {
        // The separator after a folder also opens the next one.
        from = name.end();
        let words = words(name.as_str());
        let named = &words[..named_length(&words)];
        let (Some(first), Some(last)) = (named.first(), named.last()) else {
            continue;
        };
        if has_code(named) || !applies(named) {
            continue;
        }
        output.push_str(&line[copied..name.start() + first.at.start]);
        output.push_str(&known.code(named));
        copied = name.start() + last.at.end;
    }
    output.push_str(&line[copied..]);
    output
}

/// Shows the code of every release `line` names: the ones in use, media files (a download, an
/// article's file, a subtitle) and anything written as a scene release.
pub fn hide_releases(line: &str) -> String {
    let patterns = patterns();
    let known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    let mut line = known.hide(line, true);
    for pattern in [&patterns.path_file, &patterns.quoted_file, &patterns.bare_file] {
        line = hide_captured(&line, pattern, &known, |_| true);
    }
    for pattern in [&patterns.path_folder, &patterns.quoted, &patterns.run] {
        line = hide_captured(&line, pattern, &known, is_release_shaped);
    }
    // After the shapes: `Title 2019` also starts the names of that film's other releases.
    known.hide(&line, false)
}

#[cfg(test)]
mod tests {
    use nuvio_core::streams::StreamBehaviorHints;

    use super::*;

    fn stream(name: &str, title: &str, filename: Option<&str>) -> StreamItem {
        StreamItem {
            name: Some(name.into()),
            title: Some(title.into()),
            addon_name: "Addon One".into(),
            behavior_hints: StreamBehaviorHints {
                filename: filename.map(str::to_owned),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_release_keeps_its_code_however_a_line_spells_it() {
        let code = release_code("Quiet.Harbour.2019.1080p.WEB-DL.x264-GRP");
        for spelling in [
            "Quiet.Harbour.2019.1080p.WEB-DL.x264-GRP.mkv",
            "quiet harbour 2019 1080p web-dl x264-grp",
            "Quiet_Harbour_2019_1080p_WEB_DL_x264_GRP.part01.rar",
            "Quiet%20Harbour%202019%201080p%20WEB-DL%20x264-GRP.nzb",
            "  Quiet.Harbour.2019.1080p.WEB-DL.x264-GRP  ",
        ] {
            assert_eq!(release_code(spelling), code, "{spelling}");
        }
        assert_ne!(release_code("Quiet.Harbour.2019.2160p.WEB-DL.x265-GRP"), code);
        assert_ne!(release_code("Quiet.Harbour.2019.1080p.WEB-DL.x264-OTHER"), code);
    }

    #[test]
    fn the_code_says_nothing_about_the_name() {
        let code = release_code("Quiet.Harbour.2019.1080p.WEB-DL.x264-GRP");
        let digits = code.strip_prefix("release-").unwrap();
        assert_eq!(digits.len(), 8);
        assert!(digits.bytes().all(|byte| byte.is_ascii_hexdigit()), "{code}");
        // Release names are public: without this process's key, a list of them confirms nothing.
        let name = words("Quiet.Harbour.2019.1080p.WEB-DL.x264-GRP");
        assert_eq!(code_of(&name), code);
        assert_ne!(keyed_code(&RandomState::new(), &name), code);
        assert_eq!(release_code(""), "release-unnamed");
    }

    #[test]
    fn a_label_has_the_code_and_the_technical_facts() {
        let mut release = stream(
            "Addon One 4K",
            "Quiet Harbour\nQuiet.Harbour.2019.2160p.WEB-DL.x265-LBL\n4.2 GB",
            None,
        );
        release.behavior_hints.video_size = Some(4_509_715_660);
        let code = release_code("Quiet.Harbour.2019.2160p.WEB-DL.x265-LBL");
        assert_eq!(
            release_label(&release),
            format!("release={code} resolution=2160p size=4509715660 from=\"Addon One\"")
        );
        // Without a size or a resolution, only what is known.
        assert_eq!(
            release_label(&stream("Play", "Plain Title", None)),
            format!("release={} from=\"Addon One\"", release_code("Plain Title"))
        );
        // A media server's label ends with the name its owner gave it.
        let mut server = stream("1080p", "Quiet Harbour", Some("Quiet Harbour (2019).mkv"));
        server.addon_id = "server:7".into();
        server.addon_name = "Plex · Jane's attic".into();
        assert_eq!(
            release_label(&server),
            format!(
                "release={} resolution=1080p from=\"Plex\"",
                release_code("Quiet Harbour (2019)")
            )
        );
    }

    /// The words that describe a source are not its name: two releases must not share a code.
    #[test]
    fn a_technical_line_does_not_name_the_release() {
        let first = stream("1080p WEB-DL • HDR • x265", "Harbour.One.German.DL", None);
        let second = stream("1080p WEB-DL • HDR • x265", "Harbour.Two.German.DL", None);
        assert_ne!(
            remember_release(Some(&first), None, None),
            remember_release(Some(&second), None, None)
        );
        assert_eq!(
            remember_release(Some(&first), None, None),
            release_code("Harbour.One.German.DL")
        );
    }

    #[test]
    fn a_release_in_use_is_hidden_in_free_text() {
        let release = stream(
            "Addon One",
            "Silent Orchard S02\nSilent Orchard S02E07 (Extended) German",
            Some("silent.orchard.s02e07.extended.mkv"),
        );
        let code = remember_release(
            Some(&release),
            None,
            Some("https://files.example/dl/k3y/Orchard%20Night%207.mkv?token=x"),
        );
        assert_eq!(code, release_code("silent.orchard.s02e07.extended"));
        remember_release(None, None, Some(r"D:\Downloads\Paper Harbour - S01E02 - Tide.ts"));
        for (line, expected) in [
            (
                r"Cannot open file 'D:\Downloads\Paper Harbour - S01E02 - Tide.ts'",
                format!(
                    r"Cannot open file 'D:\Downloads\{}.ts'",
                    release_code("Paper Harbour - S01E02 - Tide")
                ),
            ),
            (
                "no video in Silent.Orchard.S02E07.Extended.part03.rar (2 files)",
                format!("no video in {code}.part03.rar (2 files)"),
            ),
            (
                "Silent Orchard S02E07 (Extended) German: missing articles",
                format!("{code}: missing articles"),
            ),
            (
                "opening Orchard Night 7 failed twice",
                format!("opening {code} failed twice"),
            ),
            (
                "Orchard Nights 7 is another title",
                "Orchard Nights 7 is another title".to_owned(),
            ),
        ] {
            assert_eq!(hide_releases(line), expected);
        }
    }

    /// Addon names stay, also when an addon titles its streams with its own.
    #[test]
    fn an_addon_name_is_not_a_release() {
        let mut own = stream("4K", "Many Streams Addon\n2160p", None);
        own.addon_name = "Many Streams Addon".into();
        assert_eq!(
            release_label(&own),
            "release=release-unnamed resolution=2160p from=\"Many Streams Addon\""
        );
        let line = "addon \"Many Streams Addon\" failed after 81 ms: timeout";
        assert_eq!(hide_releases(line), line);
    }

    /// A title alone names every release of the film: it must not cut another one's name.
    #[test]
    fn a_title_in_use_does_not_change_another_code() {
        let film = remember_release(Some(&stream("Play", "Amber Lantern 2018", None)), None, None);
        let other = release_code("Amber.Lantern.2018.1080p.BluRay.x264-GRP");
        assert_ne!(film, other);
        assert_eq!(
            hide_releases("open Amber.Lantern.2018.1080p.BluRay.x264-GRP, then Amber Lantern 2018"),
            format!("open {other}, then {film}")
        );
        // The sample of a release in use is still that release.
        let whole = stream("Play", "Amber.Lantern.2018.2160p.WEB-DL.x265-GRP", None);
        let code = remember_release(Some(&whole), None, None);
        assert_eq!(
            hide_releases("skipped amber.lantern.2018.2160p.web-dl.x265-grp.sample.mkv"),
            format!("skipped {code}.sample.mkv")
        );
    }

    /// Names nobody gave: a downloaded file, an article's file, a subtitle, a scene name.
    #[test]
    fn a_release_is_hidden_by_its_shape() {
        let code = release_code;
        for (line, expected) in [
            (
                r"Cannot open file 'D:\Media\Don't Wake Compass (2019).mkv': No such file",
                format!(
                    r"Cannot open file 'D:\Media\{}).mkv': No such file",
                    code("Don't Wake Compass (2019)")
                ),
            ),
            (
                "Failed to open /mnt/disk/Rusty.Compass.2019.1080p.x264-GRP/Rusty Compass.mkv.",
                format!(
                    "Failed to open /mnt/disk/{}/{}.mkv.",
                    code("Rusty.Compass.2019.1080p.x264-GRP"),
                    code("Rusty Compass")
                ),
            ),
            (
                "Can not open external file \"Rusty Compass.en.srt\".",
                format!("Can not open external file \"{}.srt\".", code("Rusty Compass.en")),
            ),
            (
                "files 'Rusty Compass.mkv' and 'Loud Compass.mkv' are encrypted",
                format!(
                    "files '{}.mkv' and '{}.mkv' are encrypted",
                    code("Rusty Compass"),
                    code("Loud Compass")
                ),
            ),
            (
                "release Rusty_Compass_S01E02_1080p_WEB_DL_H_264_GROUP ready",
                format!(
                    "release {} ready",
                    code("Rusty_Compass_S01E02_1080p_WEB_DL_H_264_GROUP")
                ),
            ),
            (
                "tried [Rusty.Compass.S01E02.German.DL], next",
                format!("tried [{}], next", code("Rusty.Compass.S01E02.German.DL")),
            ),
            (
                "no \"Rusty Compass 2019 1080p BluRay\" here",
                format!("no \"{}\" here", code("Rusty Compass 2019 1080p BluRay")),
            ),
        ] {
            let hidden = hide_releases(line);
            assert_eq!(hidden, expected);
            assert_eq!(hide_releases(&hidden), hidden, "the same twice");
        }
    }

    #[test]
    fn lines_without_a_release_stay_as_they_are() {
        remember_release(Some(&stream("1080p", "1080p", None)), None, None);
        remember_release(Some(&stream("Stream", "Stream", None)), Some("a.mkv"), None);
        for line in [
            "[2026-12-21T22:10:10.717Z WARN  nuvio_desktop::auth] refresh failed: timed out",
            "Stream opened at 1080p",
            "search series tt0903747:1:2 addon 2/3 answered: 412 streams in 1832 ms",
            "search anime kitsu:12345:7, mal:5114:3 and tmdb:2345:1:2",
            "addon \"Addon One 4K\": debrid cache check took 81 ms",
            "engine usenet-desktop-7aa1cabcf859a259 started in 81 ms",
            "loaded libmpv from ~\\AppData\\Local\\Programs\\app\\libmpv-2.dll",
            "usenet engine: Some(\"/usr/lib/nuvio-rs/engines/nuvio-usenet\")",
            "ID3D11VideoProcessorEnumerator1 failed: 0x80070057, hwdec=d3d11va-copy",
            "Video: hevc (Main 10), yuv420p10le(tv, bt2020nc/bt2020/smpte2084), 3840x2160",
            "WebView2 131.0.2903.112, libmpv 0.39.0, Windows 10.0.26300, driver 31.0.101.5590",
            "hls: segment /library/parts/5/file.ts?X-Plex-Token=<redacted>, retrying",
            "https://files.example/<redacted> answered 404",
            "release=release-0a1b2c3d resolution=1080p size=4509715660 from=\"Addon One\"",
        ] {
            assert_eq!(hide_releases(line), line);
        }
    }

    #[test]
    fn the_oldest_releases_are_forgotten_first() {
        let mut releases = Releases::default();
        for number in 0..MAX_KNOWN + 5 {
            assert!(releases.remember(&format!("Orchard Night {number}"), "release-0a1b2c3d"));
        }
        assert!(!releases.remember("orchard.night.404.mkv", "release-0a1b2c3d"));
        assert_eq!(releases.0.len(), MAX_KNOWN);
        assert_eq!(releases.hide("Orchard Night 4", false), "Orchard Night 4");
        assert_eq!(releases.hide("Orchard Night 5", false), "release-0a1b2c3d");
        assert_eq!(
            releases.hide("orchard_night_404.mkv", false),
            "release-0a1b2c3d.mkv"
        );
    }
}
