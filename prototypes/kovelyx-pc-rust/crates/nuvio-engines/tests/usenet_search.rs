//! `BuiltInUsenetServiceTest`: the built-in search across fake Newznab indexers on loopback, with
//! stubbed TMDB metadata. No real indexer or metadata service is ever contacted.

mod common;

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use common::{CAPS, FakeIndexer, item, page};
use futures::FutureExt;
use futures::future::BoxFuture;
use nuvio_engines::debrid::DebridSettings;
use nuvio_engines::usenet::metadata::{
    UsenetEpisodeSummary, UsenetMetadataSource, UsenetSeriesDetails, UsenetTitleMetadata,
};
use nuvio_engines::usenet::model::{UsenetProvider, UsenetSourceConfiguration};
use nuvio_engines::usenet::newznab::client::NewznabClient;
use nuvio_engines::usenet::newznab::state::NewznabStateStorage;
use nuvio_engines::usenet::service::{
    BuiltInUsenetService, UsenetLabels, UsenetSearchParams, UsenetSearchUpdate,
};
use nuvio_engines::usenet::stats_models::NoStats;
use nuvio_engines::usenet::streams::{BUILT_IN_USENET_GROUP_ID, BUILT_IN_USENET_GROUP_NAME};

#[derive(Default)]
struct Memory(Mutex<Option<String>>);

impl NewznabStateStorage for Memory {
    fn load(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    fn save(&self, value: &str) {
        *self.0.lock().unwrap() = Some(value.to_owned());
    }
}

/// TMDB as the tests need it: a movie's names and year.
struct StubMetadata;

impl UsenetMetadataSource for StubMetadata {
    fn title(
        &self,
        imdb_id: Option<String>,
        _tmdb_id: Option<String>,
        _video_id: String,
        _series: bool,
        _details: Option<UsenetSeriesDetails>,
    ) -> BoxFuture<'static, Result<UsenetTitleMetadata, String>> {
        async move {
            Ok(UsenetTitleMetadata {
                imdb_id,
                tmdb_id: Some("1".into()),
                title: Some("Test Movie".into()),
                year: Some(2020),
                ..Default::default()
            })
        }
        .boxed()
    }

    fn series(
        &self,
        _tmdb_id: Option<String>,
        _video_id: String,
    ) -> BoxFuture<'static, Option<UsenetSeriesDetails>> {
        async { None }.boxed()
    }

    fn episode(
        &self,
        _tmdb_id: String,
        _season: i32,
        _episode: i32,
    ) -> BoxFuture<'static, Option<UsenetEpisodeSummary>> {
        async { None }.boxed()
    }
}

fn service(clock: Arc<AtomicI64>, runtime: tokio::runtime::Handle) -> BuiltInUsenetService {
    let time = clock.clone();
    BuiltInUsenetService {
        client: Arc::new(NewznabClient::new(
            Arc::new(Memory::default()),
            Arc::new(NoStats),
            Arc::new(|| "Nuvio/test".to_owned()),
            Arc::new(move || time.load(Ordering::Acquire)),
        )),
        metadata: Arc::new(StubMetadata),
        unplayable: None,
        labels: Arc::new(UsenetLabels::default),
        stats: Arc::new(NoStats),
        catalog: None,
        size_badges: Arc::new(|| false),
        stream_templates: Arc::new(|| None),
        clock_time: Arc::new(|at| format!("t{at}")),
        now: Arc::new(move || clock.load(Ordering::Acquire)),
        runtime,
    }
}

fn config(indexers: Vec<nuvio_engines::usenet::model::UsenetIndexer>) -> UsenetSourceConfiguration {
    UsenetSourceConfiguration {
        enabled: true,
        providers: vec![UsenetProvider {
            name: "Provider".into(),
            host: "news.invalid".into(),
            ..Default::default()
        }],
        indexers,
        progressive_results: true,
        ..Default::default()
    }
}

fn params() -> UsenetSearchParams {
    UsenetSearchParams {
        content_type: "movie".into(),
        video_id: "tt0000001".into(),
        season: None,
        episode: None,
        group_name: BUILT_IN_USENET_GROUP_NAME.into(),
        group_id: BUILT_IN_USENET_GROUP_ID.into(),
        content_id: None,
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn a_movie_search_lists_each_indexers_releases_as_streams() {
    let good = FakeIndexer::start(Arc::new(|target: &str| {
        if target.contains("t=caps") {
            return (200, vec![], CAPS.into());
        }
        (
            200,
            vec![],
            page(
                &[
                    item("Test.Movie.2020.2160p.WEB-DL.DDP5.1.H.265-GRP", 1),
                    // Another film the indexer filed under the same id.
                    item("Other.Film.2003.1080p.BluRay.x264-GRP", 2),
                ],
                2,
            ),
        )
    }));
    let broken = FakeIndexer::start(Arc::new(|_: &str| (500, vec![], "oops".into())));
    let mut second = broken.indexer();
    second.id = "broken".into();
    second.name = "Broken".into();
    let config = config(vec![good.indexer(), second]);
    let runtime = runtime();
    let service = service(
        Arc::new(AtomicI64::new(1_700_000_000_000)),
        runtime.handle().clone(),
    );
    let mut updates: Vec<UsenetSearchUpdate> = Vec::new();
    runtime.block_on(async {
        service
            .search(&config, &params(), &mut |update| updates.push(update))
            .await;
    });
    let failures: Vec<&String> = updates
        .iter()
        .filter_map(|update| update.failure.as_ref())
        .collect();
    assert_eq!(
        failures,
        [&"Broken: indexer search failed. Check the API URL, key and limits.".to_owned()]
    );
    let last = updates
        .iter()
        .rev()
        .find_map(|update| update.group.as_ref())
        .unwrap();
    assert!(!last.is_loading);
    assert_eq!(last.addon_id, BUILT_IN_USENET_GROUP_ID);
    // The other film's release is checked out against the title's year.
    assert_eq!(last.streams.len(), 1);
    let stream = &last.streams[0];
    assert_eq!(stream.name.as_deref(), Some("4K WEB-DL • HEVC"));
    assert_eq!(
        stream.title.as_deref(),
        Some("Test.Movie.2020.2160p.WEB-DL.DDP5.1.H.265-GRP")
    );
    assert!(stream.description.as_deref().unwrap().contains("DD+ 5.1"));
    assert!(stream.is_usenet());
    assert_eq!(stream.nzb_servers.len(), 1);
    assert_eq!(
        stream.behavior_hints.binge_group.as_deref(),
        Some("Built-in Usenet|test.movie.2020.2160p.web-dl.ddp5.1.h.265-grp")
    );
}

#[test]
fn nothing_is_searched_until_the_sources_are_ready() {
    let server = FakeIndexer::start(Arc::new(|_: &str| (200, vec![], CAPS.into())));
    let mut config = config(vec![server.indexer()]);
    config.enabled = false;
    let runtime = runtime();
    let service = service(Arc::new(AtomicI64::new(0)), runtime.handle().clone());
    let mut updates = Vec::new();
    runtime.block_on(async {
        service
            .search(&config, &params(), &mut |update| updates.push(update))
            .await;
    });
    assert!(updates.is_empty());
    assert_eq!(server.requests.lock().unwrap().len(), 0);
}

#[test]
fn the_stream_formatter_names_and_describes_results_when_switched_on() {
    let indexer = FakeIndexer::start(Arc::new(|target: &str| {
        if target.contains("t=caps") {
            return (200, vec![], CAPS.into());
        }
        (
            200,
            vec![],
            page(&[item("Test.Movie.2020.2160p.WEB-DL.DDP5.1.H.265-GRP", 1)], 1),
        )
    }));
    let runtime = runtime();
    let mut service = service(
        Arc::new(AtomicI64::new(1_700_000_000_000)),
        runtime.handle().clone(),
    );
    // The default name, with a description of its own.
    service.stream_templates = Arc::new(|| {
        Some(DebridSettings {
            stream_description_template: "{stream.releaseGroup}".into(),
            ..DebridSettings::default()
        })
    });
    let search = |config: &UsenetSourceConfiguration| {
        let mut updates: Vec<UsenetSearchUpdate> = Vec::new();
        runtime.block_on(async {
            service
                .search(config, &params(), &mut |update| updates.push(update))
                .await;
        });
        updates
            .into_iter()
            .rev()
            .find_map(|update| update.group)
            .unwrap()
            .streams
            .remove(0)
    };
    let mut config = config(vec![indexer.indexer()]);
    let usual = search(&config);
    assert_eq!(usual.name.as_deref(), Some("4K WEB-DL • HEVC"));
    config.use_stream_formatter = true;
    let formatted = search(&config);
    assert_eq!(formatted.name.as_deref(), Some("2160p Usenet"));
    assert_eq!(formatted.description.as_deref(), Some("GRP"));
    assert_eq!(formatted.title, usual.title);
}
