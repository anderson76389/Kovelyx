//! What other services think of a title (`DetailRatingsRow.svelte`).
use crate::desktop::Lines;
use gpui::{App, Div, FontWeight, div, prelude::*, px, rgb};
use nuvio_core::meta::MetaExternalRating;
use nuvio_trackers::mdblist::ratings::{RottenTomatoesStatus as Status, rotten_tomatoes_status};

const TEXT: f32 = 1.08;
/// The yellow of IMDb's own rating.
pub(super) const IMDB: u32 = 0xf5c518;

#[derive(Clone, Copy)]
enum Scale {
    Decimal,
    Whole,
    Percent,
}
impl Scale {
    fn show(self, value: f64) -> String {
        match self {
            Self::Decimal => format!("{:.1}", (value * 10.).round() / 10.),
            Self::Whole => format!("{:.0}", value.round()),
            Self::Percent => format!("{:.0}%", value.round()),
        }
    }
}

struct Service {
    key: &'static str,
    name: &'static str,
    logo: (&'static str, f32),
    color: u32,
    scale: Scale,
}

fn service(source: &str) -> Option<Service> {
    let (key, name, logo, color, scale) = match source {
        "imdb" => (
            "source_imdb",
            "IMDb",
            ("rating-imdb.png", 30.),
            IMDB,
            Scale::Decimal,
        ),
        "tmdb" => (
            "source_tmdb",
            "TMDB",
            ("rating-tmdb.png", 16.),
            0x01b4e4,
            Scale::Whole,
        ),
        "trakt" => (
            "source_trakt",
            "Trakt",
            ("rating-trakt.png", 16.),
            0xed1c24,
            Scale::Whole,
        ),
        "letterboxd" => (
            "source_letterboxd",
            "Letterboxd",
            ("rating-letterboxd.png", 16.),
            0x00e054,
            Scale::Decimal,
        ),
        "metacritic" => (
            "source_metacritic",
            "Metacritic",
            ("rating-metacritic.png", 16.),
            0xffcc33,
            Scale::Whole,
        ),
        "mal" => (
            "source_mal",
            "MyAnimeList",
            ("rating-mal.png", 16.),
            0x2e51a2,
            Scale::Decimal,
        ),
        "tomatoes" => (
            "source_rotten_tomatoes",
            "Rotten Tomatoes",
            ("rating-tomatoes-fresh.png", 16.),
            0xfa320a,
            Scale::Percent,
        ),
        "audience" => (
            "rating_audience_score",
            "Audience Score",
            ("rating-audience-hot.png", 16.),
            0xfa320a,
            Scale::Percent,
        ),
        _ => return None,
    };
    Some(Service {
        key,
        name,
        logo,
        color,
        scale,
    })
}

/// `RatingVisuals.logoFor` with its size: the two that were awarded something are larger.
fn mark(rating: &MetaExternalRating, service: &Service) -> (&'static str, f32, f32) {
    let (path, width) = service.logo;
    match rotten_tomatoes_status(rating) {
        Some(Status::CertifiedFresh) => ("rating-tomatoes-certified.png", 24., 24.),
        Some(Status::VerifiedHot) => ("rating-audience-verified.png", 24., 24.),
        Some(Status::Rotten) => ("rating-tomatoes-rotten.png", 16., 16.),
        Some(Status::Stale) => ("rating-audience-stale.png", 16., 16.),
        Some(Status::Fresh | Status::Hot) | None => (path, width, 16.),
    }
}

fn logo((path, width, height): (&'static str, f32, f32)) -> Div {
    let picture = super::art::bundled(path).size_full();
    div().flex_none().w(px(width)).h(px(height)).child(picture)
}

/// IMDb's logo in this size.
pub(super) fn imdb_logo(width: f32, height: f32) -> Div {
    logo(("rating-imdb.png", width, height))
}

/// IMDb's logo with its rating (`HeroImdbRating`).
pub(super) fn imdb(rating: String) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .text_color(rgb(IMDB))
        .child(logo(("rating-imdb.png", 30., 16.)))
        .child(rating)
}

/// The ratings in the order they come in.
pub(super) fn row(ratings: &[MetaExternalRating], cx: &App) -> Div {
    let entries = ratings.iter().filter_map(|rating| {
        let service = service(&rating.source)?;
        let name = crate::locale::tr(cx, service.key, service.name);
        let mark = logo(mark(rating, &service)).id(service.key).aria_label(name);
        let value = div()
            .lines(14. * TEXT, 20. * TEXT)
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(service.color))
            .child(service.scale.show(rating.value));
        let entry = div().flex().flex_none().items_center().gap(px(4.));
        Some(entry.child(mark).child(value))
    });
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(14.))
        .children(entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_service_keeps_its_own_scale() {
        let show = |source, value| service(source).unwrap().scale.show(value);
        assert_eq!(show("imdb", 7.449), "7.4");
        assert_eq!(show("letterboxd", 4.), "4.0");
        assert_eq!(show("metacritic", 81.5), "82");
        assert_eq!(show("tomatoes", 93.), "93%");
        assert!(service("other").is_none());
    }
    #[test]
    fn rotten_tomatoes_have_a_picture_for_each_state() {
        let of = |source: &str, value, is_certified| {
            let rating = MetaExternalRating {
                source: source.into(),
                value,
                is_certified,
            };
            mark(&rating, &service(source).unwrap())
        };
        assert_eq!(of("tomatoes", 92., true).0, "rating-tomatoes-certified.png");
        assert_eq!(of("tomatoes", 92., false).0, "rating-tomatoes-fresh.png");
        assert_eq!(of("tomatoes", 41., true).0, "rating-tomatoes-rotten.png");
        assert_eq!(
            of("audience", 95., true),
            ("rating-audience-verified.png", 24., 24.)
        );
        assert_eq!(of("audience", 70., true).0, "rating-audience-hot.png");
        assert_eq!(of("audience", 12., false).0, "rating-audience-stale.png");
        assert_eq!(of("imdb", 8., false), ("rating-imdb.png", 30., 16.));
        for source in ["imdb", "tmdb", "trakt", "letterboxd", "metacritic", "mal"] {
            let path = of(source, 50., false).0;
            assert!(
                gpui::AssetSource::load(&crate::assets::Assets, path)
                    .unwrap()
                    .is_some()
            );
        }
    }
}
