//! What other services know of a title: their ratings through MDBList (`MdbListMetadataService`),
//! similar titles, and the details that complete the featured titles (`HomeHeroMetaRepository`).
use super::{Data, MetaDetails, MetaPreview};
use nuvio_core::meta::{MetaExternalRating, MoreLikeThisSource};
use nuvio_trackers::mdblist::ratings::{MdbListSettings, should_fetch_for_meta};
use std::{sync::Arc, time::Duration};

/// What the profile's settings say about the ratings on Home's banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BannerRatings {
    services: MdbListSettings,
    /// The IMDb rating shows where no service's ratings do.
    pub(crate) overall: bool,
}
impl BannerRatings {
    pub(crate) fn shown(&self) -> bool {
        self.services.is_active() && self.services.show_on_hero
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct BannerMeta {
    pub(crate) details: Option<Arc<MetaDetails>>,
    pub(crate) ratings: Vec<MetaExternalRating>,
}

/// The ratings of an open title. While they are on, they stand in for its IMDb rating.
#[derive(Clone, Debug, Default)]
pub(crate) struct TitleRatings {
    pub(crate) active: bool,
    pub(crate) ratings: Vec<MetaExternalRating>,
}

/// What the title says about itself does not wait longer than this for others.
async fn soon(ratings: impl Future<Output = Vec<MetaExternalRating>>) -> Vec<MetaExternalRating> {
    let ratings = tokio::time::timeout(Duration::from_secs(5), ratings).await;
    ratings.unwrap_or_default()
}

impl Data {
    pub(crate) fn rating_settings(&self) -> MdbListSettings {
        self.tracking().ratings_settings()
    }
    /// `mdblist_settings_update`, with the changes named as there.
    pub(crate) fn change_rating_settings(&self, patch: serde_json::Value) -> super::Result<MdbListSettings> {
        let patch = serde_json::from_value(patch).map_err(super::err)?;
        // It asks nobody and only stores what changed.
        futures::executor::block_on(self.tracking().change_ratings_settings(patch))
    }

    async fn external_ratings(
        &self,
        id: &str,
        kind: &str,
        asked: &str,
        imdb: Option<&str>,
    ) -> Vec<MetaExternalRating> {
        let settings = self.rating_settings();
        let Some(disk) = &self.disk else {
            return self.tracking().ratings(id, kind, asked, imdb).await;
        };
        let scope = format!("ratings/{:?}", (id, kind, asked, imdb, &settings));
        let file = disk.metadata.file(&scope);
        let refresh = {
            let data = self.clone();
            let (id, kind, asked, imdb) = (
                id.to_owned(),
                kind.to_owned(),
                asked.to_owned(),
                imdb.map(str::to_owned),
            );
            let file = file.clone();
            async move {
                let ratings = data.tracking().ratings(&id, &kind, &asked, imdb.as_deref()).await;
                if !ratings.is_empty() && settings == data.rating_settings() {
                    let saved = ratings.clone();
                    tokio::task::spawn_blocking(move || file.write(super::now(), &saved));
                }
                ratings
            }
        };
        if let Some((ratings, stale)) = file.metadata() {
            if stale
                && let Ok(turn) = self
                    .titles
                    .turn("external-ratings", &super::disk::key(scope))
                    .try_lock_owned()
            {
                tokio::spawn(async move {
                    let _turn = turn;
                    soon(refresh).await
                });
            }
            return ratings;
        }
        refresh.await
    }

    pub(crate) async fn title_ratings(&self, m: &MetaDetails) -> TitleRatings {
        let tracking = self.tracking();
        if !tracking.ratings_settings().is_active() {
            return TitleRatings::default();
        }
        TitleRatings {
            active: true,
            ratings: self
                .external_ratings(&m.id, &m.kind, &m.id, m.imdb_id.as_deref())
                .await,
        }
    }

    /// `meta_related`: the similar titles of the service chosen for them.
    pub(crate) async fn related_titles(
        &self,
        title: MetaDetails,
    ) -> (Vec<MetaPreview>, Option<MoreLikeThisSource>) {
        let (mut titles, source) = self.tracking().related(title).await;
        if let Ok(settings) = self.native_home_settings() {
            super::home::release_filter(&mut titles, &settings);
        }
        (titles, source)
    }

    pub(crate) fn banner_ratings(&self) -> super::Result<BannerRatings> {
        let screen = self.preference(nuvio_core::meta_screen::STORAGE_KEY)?;
        Ok(BannerRatings {
            services: self.tracking().ratings_settings(),
            overall: nuvio_core::meta_screen::MetaScreenSettings::decode(screen.as_deref())
                .show_overall_ratings,
        })
    }

    /// `loadItem`: the details of one featured title and its ratings, if the banner shows them.
    pub(crate) async fn banner_meta(&self, item: &MetaPreview, settings: &BannerRatings) -> BannerMeta {
        let wanted = settings.shown();
        if wanted && should_fetch_for_meta(&item.id, &item.id, None, &settings.services) {
            let (details, ratings) = tokio::join!(
                self.meta(&item.kind, &item.id),
                soon(self.external_ratings(&item.id, &item.kind, &item.id, None))
            );
            return BannerMeta {
                details: details.ok().map(Arc::new),
                ratings,
            };
        }
        let details = self.meta(&item.kind, &item.id).await.ok();
        let ratings = match &details {
            Some(m) if wanted => {
                let imdb = m.imdb_id.as_deref();
                soon(self.external_ratings(&m.id, &m.kind, &item.id, imdb)).await
            }
            _ => Vec::new(),
        };
        BannerMeta {
            details: details.map(Arc::new),
            ratings,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_are_named_and_checked_as_in_the_release() {
        use serde_json::json;
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        let change = |patch| data.change_rating_settings(patch).unwrap();
        assert!(change(json!({ "enabled": true })).enabled);
        assert!(!change(json!({ "provider": ["trakt", false] })).use_trakt);
        assert_eq!(
            change(json!({ "moveRatingProvider": ["trakt", "imdb"] })).rating_order[0],
            "trakt"
        );
        let last = change(json!({ "apiKey": " made-up " }));
        assert!(last.is_active() && last.api_key == "made-up" && !last.use_trakt);
        assert_eq!(data.rating_settings(), last);
    }
    #[test]
    fn the_banner_shows_ratings_only_with_a_key_and_its_own_switch() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        assert!(!data.banner_ratings().unwrap().shown());
        assert!(data.banner_ratings().unwrap().overall);
        for key in ["mdblist_enabled", "mdblist_show_on_hero"] {
            data.put_preference(key, Some("true")).unwrap();
        }
        assert!(!data.banner_ratings().unwrap().shown());
        data.put_preference("mdblist_api_key", Some("made-up")).unwrap();
        assert!(data.banner_ratings().unwrap().shown());
    }
}
