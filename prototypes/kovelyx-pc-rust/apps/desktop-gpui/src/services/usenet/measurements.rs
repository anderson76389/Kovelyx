//! What the statistics page says about each source (`usenet_stats`). The counts are the app's own and
//! stay on this device; they name no release.
use super::{Data, Result};
use nuvio_engines::usenet::stats_models::{
    IndexerStatsUi, ProviderStatsUi, StatsBar, StatsBarSource, StatsContent, StatsPeriod, stats_bars,
};
use std::collections::HashMap;

/// `UsenetStatsSnapshot`: the counts by the id of the source, and the bars that compare them.
#[derive(Clone, Debug)]
pub(crate) struct Snapshot {
    pub period: StatsPeriod,
    pub content: StatsContent,
    pub indexers: HashMap<String, IndexerStatsUi>,
    pub providers: HashMap<String, ProviderStatsUi>,
    pub played: Vec<StatsBar>,
    pub grabs: Vec<StatsBar>,
    pub articles: Vec<StatsBar>,
}

impl Data {
    /// `None` where built-in Usenet does not run.
    pub(crate) fn usenet_counts(&self) -> Result<Option<Snapshot>> {
        let Some(stats) = self.tracking().usenet().counts() else {
            return Ok(None);
        };
        let sources = self.usenet_profile_config()?;
        stats.load();
        stats.flush();
        let (period, content) = (stats.period(), stats.content());
        let mut indexers = HashMap::new();
        let (mut played, mut grabs) = (vec![], vec![]);
        for source in &sources.indexers {
            let id = &source.id;
            let counts = stats.indexer(id, period, content);
            let bar = |value: Option<i32>| StatsBarSource {
                id: id.clone(),
                name: source.name.clone(),
                value: i64::from(value.unwrap_or(0)),
            };
            played.push(bar(counts.as_ref().map(|counts| counts.played)));
            grabs.push(bar(counts.as_ref().map(|counts| counts.grabs)));
            let today = stats.indexer_today(id, content);
            let shown = IndexerStatsUi::new(counts, today, stats.indexer_since(id));
            indexers.insert(id.clone(), shown);
        }
        let (mut providers, mut articles) = (HashMap::new(), vec![]);
        for source in &sources.providers {
            let id = &source.id;
            let counts = stats.provider(id, period, content);
            articles.push(StatsBarSource {
                id: id.clone(),
                name: source.name.clone(),
                value: counts.as_ref().map_or(0, |counts| counts.articles),
            });
            providers.insert(id.clone(), ProviderStatsUi::new(counts, stats.provider_since(id)));
        }
        Ok(Some(Snapshot {
            period,
            content,
            indexers,
            providers,
            played: stats_bars(played),
            grabs: stats_bars(grabs),
            articles: stats_bars(articles),
        }))
    }
    pub(crate) fn set_usenet_period(&self, period: StatsPeriod) {
        if let Some(stats) = self.tracking().usenet().counts() {
            stats.set_period(period);
        }
    }
    pub(crate) fn set_usenet_content(&self, content: StatsContent) {
        if let Some(stats) = self.tracking().usenet().counts() {
            stats.set_content(content);
        }
    }
    pub(crate) fn reset_usenet_counts(&self) {
        if let Some(stats) = self.tracking().usenet().counts() {
            stats.reset();
        }
    }
}

/// Counts something for the first sources, as a search and a session do.
#[cfg(test)]
pub(crate) fn fixture_sample(data: &Data) {
    use nuvio_engines::usenet::stats_models::{
        ContentKind, RequestOutcome, SearchOutcome, UsenetStatsRecorder,
    };
    let config = data.usenet_profile_config().unwrap();
    let stats = data.tracking().usenet().counts().unwrap();
    stats.load();
    let indexer = &config.indexers[0].id;
    let urls = vec!["http://127.0.0.1/fixture".to_owned()];
    stats.indexer_request(indexer, Some(ContentKind::Movie), RequestOutcome::Answered, 17);
    stats.indexer_search(indexer, ContentKind::Movie, SearchOutcome::Answered, 8);
    stats.remember(&urls, indexer, Some(ContentKind::Movie));
    stats.grabbed(Some(&urls[0]));
    stats.played(Some(&urls[0]));
    stats.know_providers(&config.providers);
    stats.provider_session(
        &[config.providers[0].server_url()],
        Some(ContentKind::Movie),
        r#"{"providers":[{"server":0,"articles":3,"bytes":4096,"ttfbMs":23}]}"#,
        false,
        None,
    );
}
/// Makes built-in Usenet available without an engine that runs.
#[cfg(test)]
pub(crate) fn fixture_engine() {
    let engine = std::env::current_exe().ok();
    let cache = std::env::temp_dir().join("nuvio-gpui-usenet-tests");
    nuvio_gpui_tracking::install_usenet(move || engine.clone(), cache);
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_engines::usenet::model::{UsenetIndexer, UsenetProvider, UsenetSourceConfiguration};

    #[test]
    fn the_counts_follow_the_filters_and_go_when_they_are_reset() {
        use nuvio_storage::secrets::{AesGcmCipher, SecretProtection};
        fixture_engine();
        let keys = SecretProtection::required(Some(std::sync::Arc::new(AesGcmCipher::new(&[0x31; 32]))));
        let db = nuvio_storage::Database::open_in_memory_with_protection(keys).unwrap();
        let data = crate::services::library::test_profile_data(std::sync::Arc::new(db), 2).unwrap();
        let second = UsenetIndexer {
            name: "Second".into(),
            api_url: "http://127.0.0.1:2".into(),
            ..Default::default()
        };
        let config = UsenetSourceConfiguration {
            indexers: vec![
                UsenetIndexer {
                    name: "First".into(),
                    api_url: "http://127.0.0.1:1".into(),
                    ..Default::default()
                },
                second,
            ],
            providers: vec![UsenetProvider {
                name: "Made up".into(),
                host: "127.0.0.1".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        data.save_usenet_profile_config(&config).unwrap();
        fixture_sample(&data);
        let read = || data.usenet_counts().unwrap().unwrap();
        let shown = read();
        let of = |shown: &Snapshot| shown.indexers[&config.indexers[0].id].counts;
        let counts = of(&shown).unwrap();
        assert_eq!((counts.searches, counts.grabs, counts.played), (1, 1, 1));
        assert_eq!(
            shown.providers[&config.providers[0].id].counts.unwrap().bytes,
            4096
        );
        assert_eq!(shown.grabs.len(), 2);
        // One provider has nothing to be compared with.
        assert!(shown.articles.is_empty());
        data.set_usenet_content(StatsContent::Shows);
        assert!(of(&read()).is_none());
        data.set_usenet_content(StatsContent::All);
        data.set_usenet_period(StatsPeriod::Last7Days);
        assert_eq!(of(&read()).unwrap().searches, 1);
        data.reset_usenet_counts();
        let after = read();
        assert_eq!(after.period, StatsPeriod::Last7Days);
        assert!(of(&after).is_none() && after.providers[&config.providers[0].id].counts.is_none());
    }
}
