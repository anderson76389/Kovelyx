//! `UsenetResultValues.kt`: the fields a built-in result gives the stream formatter, under the
//! names and labels a debrid stream uses, so the same templates show both. Besides its size, date
//! and indexer a release has only its name, which `release_values` reads.

use super::newznab::protocol::UsenetRelease;
use super::release_values::release_name_values;
use crate::debrid::template::{TemplateValue, TemplateValues};

const SERVICE_NAME: &str = "Usenet";

/// What a result knows beyond its release.
pub struct UsenetResultFacts<'a> {
    /// An episode's share of a season pack; `None` for any other release.
    pub episode_size: Option<i64>,
    pub failed: bool,
    /// Epoch milliseconds.
    pub now: i64,
    /// As the result's own text shows it ("72 Mbps"); `None` when unknown.
    pub bitrate: Option<&'a str>,
    /// As the result's own text shows it ("T1"); `None` when unknown.
    pub tier: Option<&'a str>,
    pub addon_name: &'a str,
}

/// `UsenetResultValues.of`.
pub fn usenet_result_values(release: &UsenetRelease, facts: &UsenetResultFacts<'_>) -> TemplateValues {
    let size = facts.episode_size.unwrap_or(release.size);
    let bytes = |value: Option<i64>| value.map_or(TemplateValue::Null, TemplateValue::Bytes);
    let text = |value: &str| TemplateValue::Text(value.to_owned());
    let mut values = release_name_values(
        &release.title,
        "",
        &release.pack_seasons,
        Some(release.ranking_facts()),
    );
    values.insert("stream.size", bytes((size > 0).then_some(size)));
    values.insert(
        "stream.folderSize",
        bytes((facts.episode_size.is_some() && release.size > 0).then_some(release.size)),
    );
    values.insert(
        "stream.indexer",
        TemplateValue::from(Some(release.indexer_name.clone()).filter(|indexer| !indexer.trim().is_empty())),
    );
    values.insert(
        "stream.age",
        TemplateValue::from(
            (release.published_at > 0)
                .then(|| format!("{}d", ((facts.now - release.published_at) / 86_400_000).max(0))),
        ),
    );
    values.insert(
        "stream.bitrate",
        TemplateValue::from(facts.bitrate.map(str::to_owned)),
    );
    values.insert("stream.tier", TemplateValue::from(facts.tier.map(str::to_owned)));
    values.insert("stream.type", text("usenet"));
    // Any release streams at once unless it already failed for good with these providers.
    values.insert("service.cached", TemplateValue::Bool(!facts.failed));
    values.insert("service.shortName", text(SERVICE_NAME));
    values.insert("service.name", text(SERVICE_NAME));
    values.insert("addon.name", text(facts.addon_name));
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::debrid::DebridSettings;
    use crate::debrid::presentation::render_templates;
    use crate::debrid::settings::formatter_defaults;

    const NOW: i64 = 1_700_000_000_000;
    const DAY: i64 = 86_400_000;

    #[derive(Default)]
    struct Case<'a> {
        size: i64,
        age_days: Option<i64>,
        episode_size: Option<i64>,
        failed: bool,
        bitrate: Option<&'a str>,
        tier: Option<&'a str>,
    }

    fn values_of(title: &str, case: &Case<'_>) -> TemplateValues {
        let published = case.age_days.map_or(0, |days| NOW - days * DAY);
        let release = UsenetRelease::new(
            title,
            "https://a.test/nzb/1",
            case.size,
            published,
            "a",
            "A",
            false,
        );
        usenet_result_values(
            &release,
            &UsenetResultFacts {
                episode_size: case.episode_size,
                failed: case.failed,
                now: NOW,
                bitrate: case.bitrate,
                tier: case.tier,
                addon_name: "Usenet",
            },
        )
    }

    fn values(title: &str) -> TemplateValues {
        values_of(title, &Case::default())
    }

    fn text(value: &str) -> TemplateValue {
        TemplateValue::Text(value.into())
    }

    fn list(values: &[&str]) -> TemplateValue {
        TemplateValue::List(values.iter().map(|value| text(value)).collect())
    }

    fn numbers(values: &[i64]) -> TemplateValue {
        TemplateValue::List(values.iter().map(|value| TemplateValue::Int(*value)).collect())
    }

    fn templates(name: &str, description: &str) -> DebridSettings {
        DebridSettings {
            stream_name_template: name.into(),
            stream_description_template: description.into(),
            ..DebridSettings::default()
        }
    }

    #[test]
    fn a_remux_gives_its_title_year_and_every_tag_under_the_debrid_labels() {
        let title = "Movie.Name.2021.2160p.UHD.BluRay.REMUX.DV.HDR10.HEVC.TrueHD.7.1.Atmos-FraMeSToR";
        let v = values_of(
            title,
            &Case {
                size: 50 << 30,
                age_days: Some(3),
                ..Case::default()
            },
        );
        assert_eq!(v["stream.title"], text("Movie Name"));
        assert_eq!(v["stream.year"], TemplateValue::Int(2021));
        assert_eq!(v["stream.resolution"], text("2160p"));
        assert_eq!(v["stream.quality"], text("BluRay REMUX"));
        assert_eq!(v["stream.visualTags"], list(&["DV", "HDR10"]));
        assert_eq!(v["stream.audioTags"], list(&["TrueHD", "Atmos"]));
        assert_eq!(v["stream.audioChannels"], list(&["7.1"]));
        assert_eq!(v["stream.encode"], text("HEVC"));
        assert_eq!(v["stream.releaseGroup"], text("FraMeSToR"));
        assert_eq!(v["stream.indexer"], text("A"));
        assert_eq!(v["stream.age"], text("3d"));
        assert_eq!(v["stream.type"], text("usenet"));
        assert_eq!(v["service.cached"], TemplateValue::Bool(true));
        let failed = values_of(
            "Movie.2020.1080p-GRP",
            &Case {
                failed: true,
                ..Case::default()
            },
        );
        assert_eq!(failed["service.cached"], TemplateValue::Bool(false));
    }

    #[test]
    fn codecs_with_their_channels_written_on_are_read() {
        let v = values("Show.Name.S02E05E06.1080p.AMZN.WEB-DL.DDP5.1.H.264-NTb");
        assert_eq!(v["stream.title"], text("Show Name"));
        assert_eq!(v["stream.season"], TemplateValue::Int(2));
        assert_eq!(v["stream.episodes"], numbers(&[5, 6]));
        assert_eq!(v["stream.seasonEpisode"], list(&["S02E05", "S02E06"]));
        assert_eq!(v["stream.network"], text("Amazon"));
        assert_eq!(v["stream.quality"], text("WEB-DL"));
        assert_eq!(v["stream.audioTags"], list(&["DD+"]));
        assert_eq!(v["stream.audioChannels"], list(&["5.1"]));
        assert_eq!(v["stream.encode"], text("AVC"));
        assert_eq!(v["stream.visualTags"], list(&[]));
        let aac = values("Movie.2020.720p.WEB.AAC2.0.x264-GRP");
        assert_eq!(aac["stream.audioTags"], list(&["AAC"]));
        assert_eq!(aac["stream.audioChannels"], list(&["2.0"]));
    }

    #[test]
    fn only_the_most_specific_dts_and_dolby_digital_labels_are_given() {
        assert_eq!(
            values("Movie.2019.1080p.BluRay.DTS-HD.MA.5.1.x264-GRP")["stream.audioTags"],
            list(&["DTS-HD MA"])
        );
        let atmos = values("Movie.2019.2160p.WEB-DL.DD+5.1.Atmos.DV.HDR10Plus.H.265-GRP");
        assert_eq!(atmos["stream.audioTags"], list(&["DD+", "Atmos"]));
        assert_eq!(atmos["stream.visualTags"], list(&["DV", "HDR10+"]));
        assert_eq!(
            values("Movie.2019.2160p.WEB-DL.HDR.10bit.x265-GRP")["stream.visualTags"],
            list(&["HDR", "10bit"])
        );
    }

    #[test]
    fn a_year_in_the_title_stays_and_title_words_are_not_read_as_tags() {
        let numbered = values("Movie.Name.2049.2017.1080p.BluRay.x264-GRP");
        assert_eq!(numbered["stream.title"], text("Movie Name 2049"));
        assert_eq!(numbered["stream.year"], TemplateValue::Int(2017));
        let year = values("1917.2019.1080p.BluRay.x264-GRP");
        assert_eq!(year["stream.title"], text("1917"));
        assert_eq!(year["stream.year"], TemplateValue::Int(2019));
        let french = values("The.French.Movie.2021.1080p.WEB-DL.DDP5.1.x264-GRP");
        assert_eq!(french["stream.languages"], list(&[]));
        assert_eq!(
            values("Movie.2021.FRENCH.1080p.WEB-DL.x264-GRP")["stream.languages"],
            list(&["fr"])
        );
        assert_eq!(
            values("Movie.2001.Extended.Remastered.1080p.BluRay.x264-GRP")["stream.edition"],
            text("Extended Remastered")
        );
    }

    #[test]
    fn a_season_pack_gives_its_seasons_and_an_episodes_share_as_its_size() {
        let v = values_of(
            "Show.S01.2160p.WEB-DL.DV.HDR.DDP5.1.H.265-GRP",
            &Case {
                size: 40 << 30,
                episode_size: Some(4 << 30),
                ..Case::default()
            },
        );
        assert_eq!(v["stream.season"], TemplateValue::Int(1));
        assert_eq!(v["stream.seasons"], numbers(&[1]));
        assert_eq!(v["stream.formattedSeasons"], text("S01"));
        assert_eq!(v["stream.episodes"], numbers(&[]));
        let (size, folder) = render_templates(
            &templates("{stream.size::bytes}", "{stream.folderSize::bytes}"),
            &v,
        );
        assert_eq!(size, "4 GB");
        assert_eq!(folder, "40 GB");
    }

    #[test]
    fn a_name_with_nothing_that_ends_the_title_keeps_every_tag_and_no_title() {
        let v = values("Movie.DV.HEVC-GRP");
        assert_eq!(v["stream.title"], TemplateValue::Null);
        assert_eq!(v["stream.visualTags"], list(&["DV"]));
    }

    #[test]
    fn the_default_name_shows_a_release_with_its_service_alone() {
        let (name, description) = render_templates(
            &DebridSettings::default(),
            &values("Movie.Name.2021.2160p.UHD.BluRay.REMUX.DV.HDR10.HEVC.TrueHD.7.1.Atmos-FraMeSToR"),
        );
        // "Instant" belongs to a debrid cache.
        assert_eq!(name, "2160p Usenet");
        // The default description is blank, so the result keeps its usual details.
        assert_eq!(description, "");
        assert_eq!(
            render_templates(&DebridSettings::default(), &values("Movie.2020-GRP")).0,
            "Usenet"
        );
    }

    fn detailed(title: &str, age_days: i64, bitrate: Option<&str>, tier: Option<&str>) -> (String, String) {
        render_templates(
            &templates(
                formatter_defaults::DETAILED_NAME_TEMPLATE,
                formatter_defaults::DETAILED_DESCRIPTION_TEMPLATE,
            ),
            &values_of(
                title,
                &Case {
                    size: 60 << 30,
                    age_days: Some(age_days),
                    bitrate,
                    tier,
                    ..Case::default()
                },
            ),
        )
    }

    #[test]
    fn the_detailed_preset_shows_a_films_fields_line_by_line() {
        let (name, description) = detailed(
            "Movie.Title.2024.2160p.UHD.BluRay.REMUX.DV.HDR10Plus.HEVC.TrueHD.Atmos.7.1-FraMeSToR",
            3,
            Some("72 Mbps"),
            Some("T1"),
        );
        assert!(
            name.starts_with("▶ 4K") && name.contains("DV") && name.ends_with("T1"),
            "{name}"
        );
        let lines: Vec<&str> = description.lines().collect();
        assert!(
            lines.iter().any(|line| line.starts_with("🔊 TrueHD Atmos 7.1")),
            "{description}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("📦 ") && line.contains("72 Mbps") && line.contains("⏳ 3d")),
            "{description}"
        );
        assert!(
            lines.iter().any(|line| line.starts_with("⚡ Usenet")
                && line.contains("🔎 A")
                && line.contains("🏷️ FraMeSToR")),
            "{description}"
        );
    }

    #[test]
    fn the_detailed_preset_shows_an_episode_and_its_network() {
        let (_, description) = detailed(
            "Show.Name.S01E01.2160p.AMZN.WEB-DL.DDP5.1.Atmos.DV.HDR10.H.265-NTb",
            12,
            None,
            None,
        );
        assert!(
            description.lines().any(|line| line.contains("S01E01")),
            "{description}"
        );
        assert!(
            description.lines().any(|line| line.contains("📺 Amazon")),
            "{description}"
        );
    }

    #[test]
    fn a_result_the_name_says_nothing_about_renders_no_name() {
        // Without resolution, quality, picture tags or tier the arrow has nothing to lead.
        assert_eq!(detailed("a1b2c3d4e5f6a7b8", 3, None, None).0, "");
        assert_eq!(
            detailed("Movie.Title.2024.BluRay-GRP", 3, None, None).0,
            "▶ BluRay"
        );
    }
}
