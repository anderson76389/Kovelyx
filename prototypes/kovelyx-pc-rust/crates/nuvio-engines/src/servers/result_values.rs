//! `ServerResultValues.kt`: the fields a media server's version gives the stream formatter, under
//! the names and labels a debrid stream uses, so the same templates show both. The file name is
//! read like a release name, together with the server's own standard words for the streams; the
//! resolution, codec and bitrate the server measured take over from the name's.

use super::models::ServerCandidate;
use crate::debrid::template::{TemplateValue, TemplateValues};
use crate::usenet::release_values::release_name_values;
use crate::usenet::text::format_decimal;

/// `ServerResultValues.of`. `service` is the kind of server (Plex, Jellyfin…), `server` its name
/// and `source` the group its results show under.
pub fn server_result_values(
    candidate: &ServerCandidate,
    service: &str,
    server: &str,
    source: &str,
) -> TemplateValues {
    let media = &candidate.media;
    let name = candidate
        .filename
        .as_deref()
        .filter(|filename| !filename.trim().is_empty())
        .unwrap_or(&candidate.title);
    let text = |value: &str| TemplateValue::Text(value.to_owned());
    let mut values = release_name_values(name, &media.labels.join(" "), &[], None);
    if let Some(lines) = media.resolution {
        values.insert("stream.resolution", text(&format!("{lines}p")));
    }
    if let Some(codec) = &media.video_codec {
        values.insert("stream.encode", text(codec));
    }
    values.insert(
        "stream.size",
        candidate
            .size_bytes
            .filter(|size| *size > 0)
            .map_or(TemplateValue::Null, TemplateValue::Bytes),
    );
    for field in ["stream.folderSize", "stream.indexer", "stream.age", "stream.tier"] {
        values.insert(field, TemplateValue::Null);
    }
    values.insert(
        "stream.bitrate",
        TemplateValue::from(media.bitrate_kbps.filter(|kbps| *kbps > 0).map(bitrate)),
    );
    values.insert("stream.filename", TemplateValue::from(candidate.filename.clone()));
    values.insert("stream.type", text("server"));
    // A server's file plays at once.
    values.insert("service.cached", TemplateValue::Bool(true));
    values.insert("service.shortName", text(service));
    values.insert("service.name", text(server));
    values.insert("addon.name", text(source));
    values
}

/// As a built-in Usenet result shows it: "72 Mbps", "8.4 Mbps".
fn bitrate(kbps: i64) -> String {
    let mbps = kbps as f64 / 1000.0;
    format!("{} Mbps", format_decimal(mbps, u32::from(mbps < 10.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debrid::DebridSettings;
    use crate::debrid::presentation::render_templates;
    use crate::servers::models::{ServerItemRef, ServerMediaFacts, ServerPlaybackTarget};

    fn candidate(filename: Option<&str>, media: ServerMediaFacts) -> ServerCandidate {
        ServerCandidate {
            target: ServerPlaybackTarget {
                item: ServerItemRef {
                    connection_id: "c1".into(),
                    item_id: "i1".into(),
                },
                media_source_id: Some("s1".into()),
            },
            title: "4K".into(),
            description: Some("HEVC • TrueHD 7.1 • MKV".into()),
            filename: filename.map(str::to_owned),
            size_bytes: Some(60 << 30),
            media,
        }
    }

    fn values(candidate: &ServerCandidate) -> TemplateValues {
        server_result_values(candidate, "Jellyfin", "Home", "Home · Jellyfin")
    }

    fn text(value: &str) -> TemplateValue {
        TemplateValue::Text(value.into())
    }

    fn list(values: &[&str]) -> TemplateValue {
        TemplateValue::List(values.iter().map(|value| text(value)).collect())
    }

    #[test]
    fn a_renamed_file_shows_the_formats_the_server_read() {
        let labels = [
            "4K HEVC Dolby Vision",
            "English - Dolby TrueHD + Dolby Atmos - 7.1 - Default",
            "truehd",
            "eng",
            "Japanese - AAC - Stereo",
            "aac",
            "jpn",
        ];
        let v = values(&candidate(
            Some("Movie Title (2024).mkv"),
            ServerMediaFacts {
                resolution: Some(2160),
                video_codec: Some("HEVC".into()),
                labels: labels.iter().map(|label| (*label).to_owned()).collect(),
                bitrate_kbps: Some(72_400),
            },
        ));
        assert_eq!(v["stream.title"], text("Movie Title"));
        assert_eq!(v["stream.year"], TemplateValue::Int(2024));
        assert_eq!(v["stream.resolution"], text("2160p"));
        assert_eq!(v["stream.encode"], text("HEVC"));
        assert_eq!(v["stream.visualTags"], list(&["DV"]));
        assert_eq!(v["stream.audioTags"], list(&["TrueHD", "AAC", "Atmos"]));
        assert_eq!(v["stream.audioChannels"], list(&["7.1"]));
        assert_eq!(v["stream.languages"], list(&["en", "ja"]));
        assert_eq!(v["stream.bitrate"], text("72 Mbps"));
        assert_eq!(v["stream.filename"], text("Movie Title (2024).mkv"));
        assert_eq!(v["service.shortName"], text("Jellyfin"));
        assert_eq!(v["service.name"], text("Home"));
        assert_eq!(v["service.cached"], TemplateValue::Bool(true));
        assert_eq!(v["stream.indexer"], TemplateValue::Null);
        assert_eq!(v["stream.age"], TemplateValue::Null);
    }

    #[test]
    fn a_release_named_file_keeps_what_its_name_says() {
        let v = values(&candidate(
            Some("Movie.Title.2024.2160p.UHD.BluRay.REMUX.HDR10.HEVC.DTS-HD.MA.7.1-GROUP.mkv"),
            ServerMediaFacts::default(),
        ));
        assert_eq!(v["stream.title"], text("Movie Title"));
        assert_eq!(v["stream.resolution"], text("2160p"));
        assert_eq!(v["stream.encode"], text("HEVC"));
        assert_eq!(v["stream.visualTags"], list(&["HDR10"]));
        assert_eq!(v["stream.audioTags"], list(&["DTS-HD MA"]));
        assert_eq!(v["stream.releaseGroup"], text("GROUP"));
        assert_eq!(v["stream.bitrate"], TemplateValue::Null);
    }

    #[test]
    fn the_servers_measurements_take_over_from_the_name() {
        let v = values(&candidate(
            Some("Movie.Title.2024.1080p.WEB-DL.x264-GROUP.mkv"),
            ServerMediaFacts {
                resolution: Some(2160),
                video_codec: Some("HEVC".into()),
                bitrate_kbps: Some(8_400),
                ..ServerMediaFacts::default()
            },
        ));
        assert_eq!(v["stream.resolution"], text("2160p"));
        assert_eq!(v["stream.encode"], text("HEVC"));
        assert_eq!(v["stream.bitrate"], text("8.4 Mbps"));
    }

    #[test]
    fn without_a_file_name_the_results_title_is_read() {
        let v = values(&candidate(None, ServerMediaFacts::default()));
        assert_eq!(v["stream.resolution"], text("2160p"));
        assert_eq!(v["stream.filename"], TemplateValue::Null);
    }

    #[test]
    fn the_default_templates_show_a_server_result_with_its_service_alone() {
        let (name, description) = render_templates(
            &DebridSettings::default(),
            &values(&candidate(
                Some("Movie Title (2024).mkv"),
                ServerMediaFacts {
                    resolution: Some(2160),
                    labels: vec!["English - Dolby TrueHD + Dolby Atmos - 7.1".into()],
                    ..ServerMediaFacts::default()
                },
            )),
        );
        // "Instant" belongs to a debrid cache.
        assert_eq!(name, "2160p Jellyfin");
        // The default description is blank, so the result keeps its usual details.
        assert_eq!(description, "");
    }

    #[test]
    fn a_tracks_own_title_is_left_out_of_the_servers_words() {
        let without = |display, title| ServerMediaFacts::without_title(Some(display), title);
        assert_eq!(
            without(
                "Commentary with Stan Lee - English - AC3",
                Some("Commentary with Stan Lee")
            )
            .as_deref(),
            Some("English - AC3")
        );
        assert_eq!(
            without("Commentary (English AC3 Stereo)", Some("Commentary")).as_deref(),
            Some("English AC3 Stereo")
        );
        assert_eq!(
            without("English (TRUEHD 7.1)", None).as_deref(),
            Some("English (TRUEHD 7.1)")
        );
        assert_eq!(
            without("Director's commentary", Some("Director's commentary")),
            None
        );
        // What is left names no service and no edition.
        let v = values(&candidate(
            Some("Movie Title (2024).mkv"),
            ServerMediaFacts {
                labels: without(
                    "Extended commentary with Stan Lee - English - AC3",
                    Some("Extended commentary with Stan Lee"),
                )
                .into_iter()
                .collect(),
                ..ServerMediaFacts::default()
            },
        ));
        assert_eq!(v["stream.network"], TemplateValue::Null);
        assert_eq!(v["stream.edition"], TemplateValue::Null);
    }

    #[test]
    fn picture_sizes_and_resolution_labels_give_standard_lines() {
        let lines = |width, height| ServerMediaFacts::lines(Some(width), Some(height));
        assert_eq!(lines(3840, 1600), Some(2160));
        assert_eq!(lines(1920, 800), Some(1080));
        assert_eq!(lines(1280, 536), Some(720));
        assert_eq!(lines(720, 576), Some(576));
        assert_eq!(ServerMediaFacts::lines(None, None), None);
        assert_eq!(ServerMediaFacts::lines_of("4k"), Some(2160));
        assert_eq!(ServerMediaFacts::lines_of("1080"), Some(1080));
        assert_eq!(ServerMediaFacts::lines_of("720p"), Some(720));
        assert_eq!(ServerMediaFacts::lines_of("sd"), Some(480));
        assert_eq!(ServerMediaFacts::lines_of(""), None);
    }

    #[test]
    fn video_codecs_read_as_release_names_write_them() {
        let label = |codec| ServerMediaFacts::codec_label(Some(codec));
        assert_eq!(label("hevc").as_deref(), Some("HEVC"));
        assert_eq!(label("h264").as_deref(), Some("AVC"));
        assert_eq!(label("av1").as_deref(), Some("AV1"));
        assert_eq!(label("vp9").as_deref(), Some("VP9"));
        assert_eq!(label(""), None);
    }
}
