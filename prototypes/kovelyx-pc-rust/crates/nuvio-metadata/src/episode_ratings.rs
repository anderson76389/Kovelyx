//! Port of per-episode IMDb ratings (`ImdbEpisodeRatingsRepository.kt`,
//! `EpisodeRatingsAlignment.kt`, `SeriesGraphApi.kt`) at `upstream/Dev` @ `3bc13a527`.

use nuvio_core::release_date::{iso_epoch_day, parse_iso_calendar_date};
use nuvio_net::HttpClient;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonEpisodeAirDate {
    pub season: Option<i32>,
    pub episode: Option<i32>,
    pub released: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExternalEpisodeRating {
    pub season: i32,
    pub episode: i32,
    pub air_date: Option<String>,
    pub rating: Option<f64>,
}

#[derive(Debug, Clone)]
struct DatedEpisode {
    season: i32,
    episode: i32,
    day: Option<i64>,
    rating: Option<f64>,
}

fn parse_air_day(value: Option<&str>) -> Option<i64> {
    let prefix: String = value?.trim().chars().take(10).collect();
    let iso = parse_iso_calendar_date(&prefix)?;
    iso_epoch_day(&iso)
}

/// Exact port of `alignEpisodeRatings` (`EpisodeRatingsAlignment.kt`):
/// aligns external season/episode ratings to addon episode coordinates when season
/// numbering differs (e.g. TVDB vs TMDB) using aired counts or ±1 day air-date matching.
pub fn align_episode_ratings(
    addon_episodes: &[AddonEpisodeAirDate],
    external_episodes: &[ExternalEpisodeRating],
    today_epoch_day: i64,
) -> BTreeMap<(i32, i32), f64> {
    let mut by_number: BTreeMap<(i32, i32), f64> = BTreeMap::new();
    for ep in external_episodes {
        if let Some(r) = ep.rating {
            by_number.insert((ep.season, ep.episode), r);
        }
    }

    let mut addon_seen = BTreeSet::new();
    let mut addon_regular: Vec<DatedEpisode> = addon_episodes
        .iter()
        .filter_map(|a| {
            let season = a.season.filter(|&s| s > 0)?;
            let episode = a.episode?;
            if !addon_seen.insert((season, episode)) {
                return None;
            }
            Some(DatedEpisode {
                season,
                episode,
                day: parse_air_day(a.released.as_deref()),
                rating: None,
            })
        })
        .collect();
    addon_regular.sort_by_key(|e| (e.season, e.episode));

    let mut ext_seen = BTreeSet::new();
    let mut external_regular: Vec<DatedEpisode> = external_episodes
        .iter()
        .filter(|e| e.season > 0)
        .filter(|e| ext_seen.insert((e.season, e.episode)))
        .map(|e| DatedEpisode {
            season: e.season,
            episode: e.episode,
            day: parse_air_day(e.air_date.as_deref()),
            rating: e.rating,
        })
        .collect();
    external_regular.sort_by_key(|e| (e.season, e.episode));

    if addon_regular.is_empty() || external_regular.is_empty() {
        return by_number;
    }

    let addon_seasons: BTreeSet<i32> = addon_regular.iter().map(|e| e.season).collect();
    let external_seasons: BTreeSet<i32> = external_regular.iter().map(|e| e.season).collect();
    if addon_seasons == external_seasons {
        return by_number;
    }

    let addon_aired: Vec<&DatedEpisode> = addon_regular
        .iter()
        .filter(|e| e.day.is_none_or(|d| d <= today_epoch_day))
        .collect();
    let external_aired: Vec<&DatedEpisode> = external_regular
        .iter()
        .filter(|e| e.day.is_none_or(|d| d <= today_epoch_day))
        .collect();
    if addon_aired.len() == external_aired.len() {
        return build_aligned_ratings(&by_number, addon_aired.into_iter().zip(external_aired).collect());
    }

    let mut addon_by_day: BTreeMap<i64, Vec<&DatedEpisode>> = BTreeMap::new();
    for ep in &addon_regular {
        if let Some(d) = ep.day {
            addon_by_day.entry(d).or_default().push(ep);
        }
    }
    let mut external_by_day: BTreeMap<i64, Vec<&DatedEpisode>> = BTreeMap::new();
    for ep in &external_regular {
        if let Some(d) = ep.day {
            external_by_day.entry(d).or_default().push(ep);
        }
    }
    if addon_by_day.is_empty() || external_by_day.is_empty() {
        return by_number;
    }

    let mut matches = Vec::new();
    for (day, same_day_addon) in addon_by_day {
        let candidate = external_by_day
            .get(&day)
            .or_else(|| external_by_day.get(&(day - 1)))
            .or_else(|| external_by_day.get(&(day + 1)));
        if let Some(same_day_ext) = candidate
            && same_day_ext.len() == same_day_addon.len()
        {
            for pair in same_day_addon.into_iter().zip(same_day_ext.iter().copied()) {
                matches.push(pair);
            }
        }
    }
    build_aligned_ratings(&by_number, matches)
}

fn build_aligned_ratings(
    by_number: &BTreeMap<(i32, i32), f64>,
    matches: Vec<(&DatedEpisode, &DatedEpisode)>,
) -> BTreeMap<(i32, i32), f64> {
    let mut out = BTreeMap::new();
    for (&(s, e), &rating) in by_number {
        if s == 0 {
            out.insert((s, e), rating);
        }
    }
    for (addon, external) in matches {
        if let Some(rating) = external.rating {
            out.insert((addon.season, addon.episode), rating);
        }
    }
    out
}

#[derive(Debug, Deserialize)]
struct SeasonRatingsDto {
    #[serde(default)]
    episodes: Vec<EpisodeRatingDto>,
}

#[derive(Debug, Deserialize)]
struct EpisodeRatingDto {
    season_number: Option<i32>,
    episode_number: Option<i32>,
    vote_average: Option<f64>,
    air_date: Option<String>,
}

async fn request_season_ratings(
    http: &HttpClient,
    base_url: &str,
    show_id: &str,
) -> Vec<ExternalEpisodeRating> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Vec::new();
    }
    let url = format!("{base}/api/shows/{show_id}/season-ratings");
    let headers = vec![("Accept".to_string(), "application/json".to_string())];
    let Ok(resp) = http.request("GET", &url, &headers, None, REQUEST_TIMEOUT).await else {
        return Vec::new();
    };
    if !(200..300).contains(&resp.status) || resp.body.trim().is_empty() {
        return Vec::new();
    }
    let Ok(seasons) = serde_json::from_str::<Vec<SeasonRatingsDto>>(&resp.body) else {
        return Vec::new();
    };
    seasons
        .into_iter()
        .flat_map(|s| s.episodes)
        .filter_map(|ep| {
            Some(ExternalEpisodeRating {
                season: ep.season_number?,
                episode: ep.episode_number?,
                air_date: ep.air_date,
                rating: ep.vote_average.filter(|&v| v > 0.0),
            })
        })
        .collect()
}

/// Fetches and aligns per-episode IMDb ratings (primary Tapframe by IMDb ID, fallback
/// SeriesGraph by TMDB ID), returning `"season:episode" -> rating` for JSON serialization.
pub async fn fetch_aligned_episode_ratings(
    http: &HttpClient,
    tapframe_base_url: &str,
    seriesgraph_base_url: &str,
    imdb_id: Option<&str>,
    tmdb_id: Option<i64>,
    addon_episodes: &[AddonEpisodeAirDate],
    today_epoch_day: i64,
) -> BTreeMap<String, f64> {
    let norm_imdb = imdb_id
        .map(|s| s.trim().split(':').next().unwrap_or(""))
        .filter(|s| s.len() > 2 && s[..2].eq_ignore_ascii_case("tt"));

    let mut external = Vec::new();
    if let Some(id) = norm_imdb {
        let primary = request_season_ratings(http, tapframe_base_url, id).await;
        if primary.iter().any(|e| e.rating.is_some()) {
            external = primary;
        }
    }
    if external.is_empty()
        && let Some(tid) = tmdb_id.filter(|&v| v > 0)
    {
        external = request_season_ratings(http, seriesgraph_base_url, &tid.to_string()).await;
    }
    if external.is_empty() {
        return BTreeMap::new();
    }
    align_episode_ratings(addon_episodes, &external, today_epoch_day)
        .into_iter()
        .map(|((s, e), r)| (format!("{s}:{e}"), r))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_net::NetConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn aligns_mismatched_seasons_by_aired_order_and_keeps_specials() {
        let addon = vec![
            AddonEpisodeAirDate {
                season: Some(1),
                episode: Some(1),
                released: Some("2024-01-01".into()),
            },
            AddonEpisodeAirDate {
                season: Some(1),
                episode: Some(2),
                released: Some("2024-01-08".into()),
            },
        ];
        let external = vec![
            ExternalEpisodeRating {
                season: 0,
                episode: 1,
                air_date: None,
                rating: Some(7.5),
            },
            ExternalEpisodeRating {
                season: 1,
                episode: 1,
                air_date: Some("2024-01-01".into()),
                rating: Some(8.2),
            },
            ExternalEpisodeRating {
                season: 2,
                episode: 1,
                air_date: Some("2024-01-08".into()),
                rating: Some(9.1),
            },
        ];
        let today = iso_epoch_day("2026-01-01").unwrap();
        let aligned = align_episode_ratings(&addon, &external, today);
        assert_eq!(aligned.get(&(0, 1)), Some(&7.5));
        assert_eq!(aligned.get(&(1, 1)), Some(&8.2));
        assert_eq!(aligned.get(&(1, 2)), Some(&9.1));
    }

    #[tokio::test]
    async fn fetches_primary_tapframe_and_aligns_over_loopback_http() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /api/shows/tt0903747/season-ratings "));
            let body = r#"[{"episodes":[{"season_number":1,"episode_number":1,"vote_average":9.0,"air_date":"2008-01-20"}]}]"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
        });

        let http = HttpClient::new(NetConfig::default()).unwrap();
        let base = format!("http://{addr}");
        let ratings = fetch_aligned_episode_ratings(
            &http,
            &base,
            "",
            Some("tt0903747"),
            None,
            &[AddonEpisodeAirDate {
                season: Some(1),
                episode: Some(1),
                released: Some("2008-01-20".into()),
            }],
            iso_epoch_day("2026-12-13").unwrap(),
        )
        .await;
        assert_eq!(ratings.get("1:1"), Some(&9.0));
        server.await.unwrap();
    }
}
