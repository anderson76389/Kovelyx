//! What a featured title says about itself (`HomeHeroMetaRepository`, `HomeHeroMetaRows`): what its
//! catalog knows at once, and its details a moment later.
use super::*;
use crate::locale::tr;
use crate::locale_format::{media_status, release_date, runtime};
use gpui::App;
use nuvio_core::meta::MetaExternalRating;
use services::ratings::{BannerMeta, BannerRatings};
use std::collections::HashMap;

/// The titles rest this long before their details are asked for.
const REST: Duration = Duration::from_millis(400);
const AT_ONCE: usize = 4;
const TEXT: f32 = 1.08;

#[derive(Default)]
pub(in crate::desktop) struct Details {
    pub(super) settings: Option<BannerRatings>,
    /// The titles and settings of the last load.
    asked: Option<(Vec<String>, BannerRatings)>,
    load: u64,
    worker: Option<tokio::task::AbortHandle>,
    known: HashMap<String, BannerMeta>,
}
impl Drop for Details {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}

impl Player {
    /// Asks for the details of the titles shown, unless that was done for the same ones.
    pub(super) fn load_hero_details(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let home = &mut a.home;
        let details = &mut home.hero_details;
        let Some(settings) = details.settings.clone() else {
            return;
        };
        let keys: Vec<_> = home.slides.iter().map(MetaPreview::stable_key).collect();
        let wanted = (keys, settings);
        if details.asked.as_ref() == Some(&wanted) {
            return;
        }
        if let Some(worker) = details.worker.take() {
            worker.abort();
        }
        details.known.retain(|key, _| wanted.0.contains(key));
        if !wanted.1.shown() {
            // They go with the switch, not with the next answer.
            for meta in details.known.values_mut() {
                meta.ratings.clear();
            }
        }
        let settings = wanted.1.clone();
        details.asked = Some(wanted);
        details.load = preview_epoch();
        let token = details.load;
        let mut items = home.slides.clone();
        let first = home.pager.index(items.len());
        items.rotate_left(first);
        if items.is_empty() {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let worker = rt().spawn(async move {
            use futures::StreamExt;
            let after = tokio::time::Instant::now() + REST;
            let saved = data.saved_details(&items);
            items.sort_by_key(|item| !saved.contains(&item.stable_key()));
            futures::stream::iter(items)
                .for_each_concurrent(AT_ONCE, |item| {
                    let (data, settings, tx) = (&data, &settings, &tx);
                    let ready = saved.contains(&item.stable_key());
                    async move {
                        if !ready {
                            tokio::time::sleep_until(after).await;
                        }
                        let meta = data.banner_meta(&item, settings).await;
                        let _ = tx.send((item.stable_key(), meta)).await;
                    }
                })
                .await;
        });
        details.worker = Some(worker.abort_handle());
        cx.spawn(async move |this, cx| {
            while let Some((key, meta)) = rx.recv().await {
                let current = this
                    .update(cx, |v, cx| {
                        let Some(a) = v.desktop.as_mut().filter(|a| a.home.hero_details.load == token) else {
                            return false;
                        };
                        let known = &mut a.home.hero_details.known;
                        let before = known.get(&key).and_then(|meta| meta.details.clone());
                        let details = meta.details.or(before);
                        known.insert(key, BannerMeta { details, ..meta });
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    break;
                }
            }
        })
        .detach();
    }
}

fn given(value: Option<&String>) -> Option<String> {
    let value = value?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

pub(in crate::desktop) fn capitalized(word: &str) -> String {
    let mut rest = word.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).collect()
}

/// What the two lines tell, before it is put into the interface's language.
#[derive(Debug, Default, PartialEq)]
struct Facts {
    series: bool,
    genre: Option<String>,
    runtime: Option<String>,
    released: Option<String>,
    age_rating: Option<String>,
    status: Option<String>,
    imdb: Option<String>,
    language: Option<String>,
}
impl Facts {
    /// `withHeroMeta`: the details count wherever they say something.
    fn new(item: &MetaPreview, meta: Option<&BannerMeta>, overall: bool) -> Self {
        let details = meta.and_then(|meta| meta.details.as_deref());
        let or = |own: Option<&String>, theirs: Option<&String>| given(theirs).or_else(|| given(own));
        let genres = details.map(|m| &m.genres).filter(|genres| !genres.is_empty());
        let rating = or(
            item.imdb_rating.as_ref(),
            details.and_then(|m| m.imdb_rating.as_ref()),
        );
        let rated_elsewhere = meta.is_some_and(|meta| !meta.ratings.is_empty());
        Self {
            series: matches!(item.kind.trim().to_lowercase().as_str(), "series" | "tv"),
            genre: given(genres.unwrap_or(&item.genres).first()),
            runtime: or(item.runtime.as_ref(), details.and_then(|m| m.runtime.as_ref())),
            released: given(item.release_info.as_ref()),
            age_rating: given(details.and_then(|m| m.age_rating.as_ref())),
            status: or(item.status.as_ref(), details.and_then(|m| m.status.as_ref())),
            imdb: rating
                .filter(|_| overall && !rated_elsewhere)
                .and_then(|raw| raw.parse::<f32>().ok())
                .filter(|value| value.is_finite() && *value > 0.)
                .map(|value| format!("{:.1}", (value * 10.).round() / 10.)),
            language: given(details.and_then(|m| m.language.as_ref())).map(|code| code.to_uppercase()),
        }
    }
    /// A film without a badge has its rating on the first line.
    fn rated_first(&self) -> bool {
        !self.series && self.age_rating.is_none() && self.status.is_none()
    }
}

/// Puts the parts of a line side by side with a dot between them.
fn line(parts: Vec<Div>, ink: u32) -> Div {
    let mut line = div().flex().items_center().gap(px(8.)).w_full().min_w_0();
    for (n, part) in parts.into_iter().enumerate() {
        if n > 0 {
            line = line.child(
                div()
                    .flex_none()
                    .size(px(4.))
                    .rounded_full()
                    .bg(rgba(ink << 8 | 179)),
            );
        }
        line = line.child(part);
    }
    line
}

fn frame(badges: &[String], ink: u32) -> Div {
    let edge = rgba(ink << 8 | 140);
    let mut frame = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .border_1()
        .border_color(edge)
        .rounded(px(6.))
        .px(px(8.))
        .py(px(4.))
        .one_line(12. * TEXT, 14. * TEXT);
    for (n, badge) in badges.iter().enumerate() {
        if n > 0 {
            frame = frame.child(div().w(px(1.)).h(px(12.)).bg(edge));
        }
        frame = frame.child(badge.clone());
    }
    frame
}

/// The lines under the title.
pub(super) fn lines(a: &Desktop, item: &MetaPreview, ink: u32, cx: &App) -> Div {
    let details = &a.home.hero_details;
    let meta = details.known.get(&item.stable_key());
    let overall = details.settings.as_ref().is_none_or(|s| s.overall);
    let ratings: &[MetaExternalRating] = meta.map_or(&[], |meta| &meta.ratings);
    let facts = Facts::new(item, meta, overall);
    let word = |text: String| div().flex_none().child(text);
    let kind = match item.kind.trim().to_lowercase().as_str() {
        "movie" => tr(cx, "media_movie", "Movie").to_owned(),
        "series" => tr(cx, "media_series", "Series").to_owned(),
        _ => capitalized(&item.kind),
    };
    let rated_first = facts.rated_first();
    let mut first = vec![word(kind)];
    first.extend(facts.genre.map(|genre| {
        div()
            .min_w_0()
            .truncate()
            .lines(14. * TEXT, 18. * TEXT)
            .child(genre)
    }));
    first.extend(facts.runtime.and_then(|raw| runtime(cx, &raw)).map(word));
    first.extend(facts.released.map(|raw| word(release_date(cx, &raw))));
    let state = facts
        .status
        .map(|raw| media_status(cx, &raw, facts.series).to_uppercase());
    let badges: Vec<_> = facts.age_rating.into_iter().chain(state).collect();
    let mut second = Vec::new();
    if !badges.is_empty() {
        second.push(frame(&badges, ink));
    }
    if let Some(imdb) = facts.imdb.map(crate::desktop::ratings::imdb) {
        if rated_first {
            first.push(imdb);
        } else {
            second.push(imdb);
        }
    }
    second.extend(facts.language.map(word));
    col()
        .w_full()
        .gap(px(8.))
        .one_line(14. * TEXT, 18. * TEXT)
        .font_weight(FontWeight::SEMIBOLD)
        .child(line(first, ink))
        .when(!second.is_empty(), |lines| lines.child(line(second, ink)))
        .when(!ratings.is_empty(), |lines| {
            lines.child(crate::desktop::ratings::row(ratings, cx))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_core::meta::MetaDetails;

    fn film() -> MetaPreview {
        MetaPreview {
            id: "tt1".into(),
            kind: "movie".into(),
            genres: vec!["Drama".into()],
            runtime: Some("105 min".into()),
            release_info: Some("2026".into()),
            imdb_rating: Some("7.44".into()),
            ..Default::default()
        }
    }

    #[test]
    fn a_film_without_badges_has_its_rating_on_the_first_line() {
        let bare = Facts::new(&film(), None, true);
        assert_eq!(bare.imdb.as_deref(), Some("7.4"));
        assert!(bare.rated_first());
        assert_eq!(Facts::new(&film(), None, false).imdb, None);
        let released = MetaPreview {
            status: Some("Released".into()),
            ..film()
        };
        assert!(!Facts::new(&released, None, true).rated_first());
    }

    #[test]
    fn the_details_complete_what_the_catalog_said() {
        let details = MetaDetails {
            genres: vec!["Crime".into(), "Drama".into()],
            runtime: Some("2h".into()),
            age_rating: Some("TV-MA".into()),
            language: Some("en".into()),
            imdb_rating: Some(" ".into()),
            ..Default::default()
        };
        let mut meta = BannerMeta {
            details: Some(Arc::new(details)),
            ratings: Vec::new(),
        };
        let show = MetaPreview {
            kind: "series".into(),
            status: Some("Returning Series".into()),
            ..film()
        };
        let known = Facts::new(&show, Some(&meta), true);
        assert_eq!(known.genre.as_deref(), Some("Crime"));
        assert_eq!(known.runtime.as_deref(), Some("2h"));
        assert_eq!(known.released.as_deref(), Some("2026"));
        assert_eq!(known.language.as_deref(), Some("EN"));
        assert_eq!(known.imdb.as_deref(), Some("7.4"));
        assert!(!known.rated_first());
        meta.ratings.push(MetaExternalRating {
            source: "trakt".into(),
            value: 80.,
            is_certified: false,
        });
        assert_eq!(Facts::new(&show, Some(&meta), true).imdb, None);
        assert_eq!(capitalized("anime"), "Anime");
    }
}
