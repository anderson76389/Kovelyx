//! `NewznabClientTest` / `NewznabIndexerStatesTest`: the indexer client against a fake Newznab
//! server on loopback. No real indexer is ever contacted.

mod common;

use common::{CAPS, FakeIndexer, item, page};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use nuvio_engines::usenet::model::UsenetIndexer;
use nuvio_engines::usenet::newznab::client::NewznabClient;
use nuvio_engines::usenet::newznab::protocol::{NewznabError, UsenetSearchRequest};
use nuvio_engines::usenet::newznab::state::{NewznabStateStorage, UsenetIndexerProblem};
use nuvio_engines::usenet::stats_models::{ContentKind, RequestOutcome, UsenetStatsRecorder};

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

#[derive(Default)]
struct Counted(Mutex<Vec<(Option<ContentKind>, RequestOutcome)>>);

impl UsenetStatsRecorder for Counted {
    fn indexer_request(
        &self,
        _indexer: &str,
        kind: Option<ContentKind>,
        outcome: RequestOutcome,
        _elapsed: i64,
    ) {
        self.0.lock().unwrap().push((kind, outcome));
    }
}

fn client(clock: Arc<AtomicI64>, stats: Arc<Counted>) -> NewznabClient {
    NewznabClient::new(
        Arc::new(Memory::default()),
        stats,
        Arc::new(|| "Nuvio/test".to_owned()),
        Arc::new(move || clock.load(Ordering::Acquire)),
    )
}

fn movie() -> UsenetSearchRequest {
    UsenetSearchRequest {
        imdb_id: Some("tt0000001".into()),
        title: Some("Test Movie".into()),
        year: Some(2020),
        ..Default::default()
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn capabilities_are_cached_and_searches_read_pages_until_the_total() {
    let server = FakeIndexer::start(Arc::new(|target: &str| {
        if target.contains("t=caps") {
            return (
                200,
                vec![("X-RateLimit-Daily-Remaining".into(), "42".into())],
                CAPS.into(),
            );
        }
        let offset: usize = target
            .split(['?', '&'])
            .find_map(|part| part.strip_prefix("offset="))
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        let items: Vec<String> = (offset..(offset + 2).min(3))
            .map(|i| item(&format!("Test.Movie.2020.1080p.WEB-DL-G{i}"), i))
            .collect();
        (200, vec![], page(&items, 3))
    }));
    let stats = Arc::new(Counted::default());
    let client = client(Arc::new(AtomicI64::new(1_000)), stats.clone());
    let indexer = server.indexer();
    runtime().block_on(async {
        let caps = client.capabilities(&indexer, false).await.unwrap();
        assert_eq!(caps.limit, 2);
        // Cached: no second request.
        client.capabilities(&indexer, false).await.unwrap();
        assert_eq!(server.count("t=caps"), 1);
        let found = client.search(&indexer, &movie(), &caps, 0).await.unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0].nzb_url,
            format!("http://127.0.0.1:{}/getnzb/0.nzb?apikey=TESTKEY", server.port)
        );
        assert_eq!(server.count("t=movie"), 2);
        // A fetch limit stops after the first page.
        let limited = client.search(&indexer, &movie(), &caps, 2).await.unwrap();
        assert_eq!(limited.len(), 2);
    });
    let status = client.status(&indexer);
    assert_eq!(status.api_hits_left, Some(42));
    assert_eq!(status.problem, None);
    assert!(server.count("ua=Nuvio/test") >= 4);
    assert!(
        stats
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|(kind, outcome)| *kind == Some(ContentKind::Movie) && *outcome == RequestOutcome::Answered)
    );
}

#[test]
fn throttling_opens_a_cooldown_that_skips_requests() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let server = FakeIndexer::start(Arc::new(move |_target: &str| {
        counter.fetch_add(1, Ordering::AcqRel);
        (429, vec![("Retry-After".into(), "120".into())], String::new())
    }));
    let clock = Arc::new(AtomicI64::new(10_000));
    let client = client(clock.clone(), Arc::new(Counted::default()));
    let indexer = server.indexer();
    runtime().block_on(async {
        let error = client.capabilities(&indexer, false).await.unwrap_err();
        assert_eq!(error, NewznabError::Cooldown(10_000 + 120_000));
        let again = client.capabilities(&indexer, false).await.unwrap_err();
        assert!(matches!(again, NewznabError::Cooldown(_)));
        assert_eq!(hits.load(Ordering::Acquire), 1);
        // A live check ignores the cooldown.
        let _ = client.capabilities(&indexer, true).await;
        assert_eq!(hits.load(Ordering::Acquire), 2);
    });
    assert_eq!(client.status(&indexer).paused_until, 130_000);
}

#[test]
fn errors_are_classified_and_never_carry_the_key() {
    let server = FakeIndexer::start(Arc::new(|target: &str| {
        if target.contains("t=caps") {
            (
                200,
                vec![],
                "<error code=\"100\" description=\"Incorrect user credentials\"/>".into(),
            )
        } else {
            (200, vec![], "<html>login</html>".into())
        }
    }));
    let client = client(Arc::new(AtomicI64::new(0)), Arc::new(Counted::default()));
    let indexer = server.indexer();
    runtime().block_on(async {
        let error = client.verify(&indexer).await.unwrap_err();
        assert_eq!(error, NewznabError::Auth);
        assert!(!error.to_string().contains("TESTKEY"));
    });
    assert_eq!(client.status(&indexer).problem, Some(UsenetIndexerProblem::Auth));
    // Nothing listens on a closed port: unreachable.
    let closed = UsenetIndexer {
        api_url: "http://127.0.0.1:9".into(),
        ..server.indexer()
    };
    runtime().block_on(async {
        let error = client.capabilities(&closed, true).await.unwrap_err();
        assert_eq!(error, NewznabError::Unreachable);
    });
    assert_eq!(
        client.status(&closed).problem,
        Some(UsenetIndexerProblem::Unreachable)
    );
}

#[test]
fn a_season_search_adds_packs_and_rejections_are_remembered() {
    let server = FakeIndexer::start(Arc::new(|target: &str| {
        if target.contains("t=caps") {
            return (200, vec![], CAPS.into());
        }
        if target.contains("ep=") {
            return (200, vec![], page(&[item("Show.S01E02.1080p.WEB-DL-A", 1)], 1));
        }
        (
            200,
            vec![],
            page(
                &[
                    item("Show.S01.1080p.WEB-DL-B", 2),
                    item("Show.S02.1080p.WEB-DL-C", 3),
                ],
                2,
            ),
        )
    }));
    let client = client(Arc::new(AtomicI64::new(0)), Arc::new(Counted::default()));
    let indexer = server.indexer();
    let request = UsenetSearchRequest {
        imdb_id: Some("tt0000002".into()),
        title: Some("Show".into()),
        season: Some(1),
        episode: Some(2),
        series: true,
        ..Default::default()
    };
    runtime().block_on(async {
        let caps = client.capabilities(&indexer, false).await.unwrap();
        let found = client.search(&indexer, &request, &caps, 0).await.unwrap();
        let titles: Vec<&str> = found.iter().map(|release| release.title.as_str()).collect();
        assert_eq!(titles, ["Show.S01E02.1080p.WEB-DL-A", "Show.S01.1080p.WEB-DL-B"]);
        // The next episode reuses the season's packs.
        let next = UsenetSearchRequest {
            episode: Some(3),
            ..request.clone()
        };
        client.search(&indexer, &next, &caps, 0).await.unwrap();
        let season_requests = server
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.contains("t=tvsearch") && !r.contains("ep="))
            .count();
        assert_eq!(season_requests, 1);
    });
}
