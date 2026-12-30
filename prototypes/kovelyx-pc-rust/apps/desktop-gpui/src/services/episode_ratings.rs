//! The rating of each episode on IMDb (`ImdbEpisodeRatingsRepository`).
use super::{Data, people::bundled_key};
use nuvio_core::meta::MetaDetails;
use nuvio_metadata::{
    episode_ratings::{AddonEpisodeAirDate, fetch_aligned_episode_ratings},
    parental_guide::extract_tmdb_id,
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// By season and episode.
pub(crate) type Ratings = HashMap<(i32, i32), f64>;

/// `CACHE_TTL_MS`, and how long a series without ratings is not asked for again.
const KEPT: Duration = Duration::from_secs(30 * 60);
const NONE_KEPT: Duration = Duration::from_secs(2 * 60);

fn server() -> &'static str {
    let named = option_env!("IMDB_RATINGS_API_BASE_URL").filter(|base| !base.is_empty());
    named.or(option_env!("IMDB_RATINGS_BASE_URL")).unwrap_or_default()
}

/// `isSeriesLikeForEpisodeRatings`.
fn has_episodes(m: &MetaDetails) -> bool {
    let numbered = |video: &nuvio_core::meta::MetaVideo| video.season.is_some() && video.episode.is_some();
    nuvio_trackers::progress::is_series_like(&m.kind, false) && m.videos.iter().any(numbered)
}

impl Data {
    /// None while the profile does not want to see them.
    pub(crate) async fn episode_ratings(&self, m: &MetaDetails) -> Arc<Ratings> {
        if !self.meta_screen.episode_ratings_visibility.show_ratings() || !has_episodes(m) {
            return Arc::default();
        }
        let id = match extract_tmdb_id(&m.id) {
            Some(id) => Some(id),
            None => self.series_number(m).await,
        };
        match id {
            Some(id) => self.ratings_from(server(), id, m).await,
            None => Arc::default(),
        }
    }

    async fn series_number(&self, m: &MetaDetails) -> Option<i64> {
        let settings = self.tmdb_settings().ok()?;
        let key = settings.effective_api_key(bundled_key());
        let known = self.metadata.tmdb();
        let id = known.ensure_tmdb_id(key, &m.id, &m.kind, m.imdb_id.as_deref());
        id.await?.trim().parse().ok()
    }

    async fn ratings_from(&self, server: &str, id: i64, m: &MetaDetails) -> Arc<Ratings> {
        type Known = HashMap<(i64, usize), (Instant, Arc<Ratings>)>;
        static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
        // An addon may number a series in another way, or have more of its episodes by now.
        let key = (id, m.videos.len());
        let known = |use_it: &mut dyn FnMut(&mut Known)| {
            let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
            use_it(known.get_or_insert_default());
        };
        let mut found = None;
        known(&mut |known| {
            known.retain(|_, (since, ratings)| {
                since.elapsed() < if ratings.is_empty() { NONE_KEPT } else { KEPT }
            });
            found = known.get(&key).map(|(_, ratings)| ratings.clone());
        });
        if let Some(found) = found {
            return found;
        }
        let videos = m.videos.iter();
        let episodes: Vec<_> = videos
            .map(|video| AddonEpisodeAirDate {
                season: video.season,
                episode: video.episode,
                released: video.released.clone(),
            })
            .collect();
        let today = nuvio_core::release_date::now_epoch_ms() / 86_400_000;
        let http = self.client.http();
        let ratings = fetch_aligned_episode_ratings(http, "", server, None, Some(id), &episodes, today).await;
        let numbers = |name: &str| {
            let (season, episode) = name.split_once(':')?;
            Some((season.parse().ok()?, episode.parse().ok()?))
        };
        let ratings = ratings.iter();
        let ratings = ratings.filter_map(|(name, rating)| Some((numbers(name)?, *rating)));
        let ratings: Arc<Ratings> = Arc::new(ratings.collect());
        known(&mut |known| {
            known.insert(key, (Instant::now(), ratings.clone()));
        });
        ratings
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::meta::MetaVideo;
    use std::io::{Read, Write};

    #[tokio::test]
    async fn the_ratings_of_a_series_are_asked_for_once() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut request = [0; 2048];
            let length = client.read(&mut request).unwrap();
            let body = r#"[{"episodes":[{"season_number":1,"episode_number":2,"vote_average":8.4,"air_date":"2020-01-08"},{"season_number":1,"episode_number":1,"vote_average":0,"air_date":"2020-01-01"}]}]"#;
            write!(
                client,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            String::from_utf8_lossy(&request[..length]).into_owned()
        });
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        let episode = |number: i32| MetaVideo {
            season: Some(1),
            episode: Some(number),
            released: Some(format!("2020-01-{:02}", (number - 1) * 7 + 1)),
            ..Default::default()
        };
        let mut series = MetaDetails {
            id: "tmdb:987654321".into(),
            kind: "series".into(),
            videos: vec![episode(1), episode(2)],
            ..Default::default()
        };
        assert!(has_episodes(&series));
        for _ in 0..2 {
            let ratings = data.ratings_from(&server, 987_654_321, &series).await;
            assert_eq!(*ratings, Ratings::from([((1, 2), 8.4)]));
        }
        let asked = asked.join().unwrap();
        assert!(asked.starts_with("GET /api/shows/987654321/season-ratings "));
        series.kind = "movie".into();
        assert!(!has_episodes(&series) && data.episode_ratings(&series).await.is_empty());
    }
}
