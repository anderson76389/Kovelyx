//! Once-per-person projection of the official popular/latest/upcoming rails.
//! Each index refers to the original movie-then-TV iterator; opening a card
//! still uses that exact entry's actual media type and provider ID.
use std::collections::HashSet;

#[derive(Clone, Copy)]
pub(super) struct Credit<'a> {
    pub id: &'a str,
    pub date: Option<&'a str>,
    pub popularity: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct CreditProjection {
    /// Distinct-by-id count used in the wide identity sidebar.
    pub unique: usize,
    pub since_year: Option<i32>,
    pub popular: Vec<usize>,
    pub latest: Vec<usize>,
    pub upcoming: Vec<usize>,
}

impl CreditProjection {
    pub(super) fn project<'a>(rows: impl IntoIterator<Item = Credit<'a>>, today: &str) -> Self {
        // Keep the *first* matching ID just as the reference does. Distinct by
        // display label (or synthetic global index) would change the click target.
        let mut seen = HashSet::new();
        let all: Vec<_> = rows
            .into_iter()
            .enumerate()
            .filter(|(_, row)| seen.insert(row.id))
            .collect();
        let mut popular: Vec<_> = all.iter().collect();
        let popularity = |v: Option<f64>| v.filter(|v| v.is_finite()).unwrap_or_default();
        popular.sort_by(|(_, a), (_, b)| popularity(b.popularity).total_cmp(&popularity(a.popularity)));
        let dated: Vec<_> = all
            .iter()
            .filter_map(|(i, v)| v.date.map(|date| (*i, date)))
            .collect();
        let since_year = dated
            .iter()
            .filter_map(|(_, d)| {
                d.get(..4)
                    .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))?
                    .parse::<i32>()
                    .ok()
            })
            .min();
        let (mut latest, mut upcoming): (Vec<_>, Vec<_>) = dated.into_iter().partition(|(_, d)| *d <= today);
        latest.sort_by(|(_, a), (_, b)| b.cmp(a));
        upcoming.sort_by_key(|(_, a)| *a);
        Self {
            unique: all.len(),
            since_year,
            popular: popular.into_iter().map(|(i, _)| *i).collect(),
            latest: latest.into_iter().map(|(i, _)| i).collect(),
            upcoming: upcoming.into_iter().map(|(i, _)| i).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row<'a>(id: &'a str, date: Option<&'a str>, popularity: Option<f64>) -> Credit<'a> {
        Credit { id, date, popularity }
    }

    #[test]
    fn stable_provider_id_dedup_and_actual_credit_source_index() {
        let p = CreditProjection::project(
            [
                row("tmdb:7", Some("2026-12-22"), Some(10.)),
                row("tmdb:8", Some("2020-03-01"), Some(10.)),
                row("tmdb:7", Some("2012-01-01"), Some(99.)), // first wins even across movie/TV
                row("tt009", Some("2027-01-01"), Some(20.)),
                row("tmdb:10", None, None),
                row("tt011", Some("2026-12-25"), None),
            ],
            "2026-12-22",
        );
        assert_eq!(p.unique, 5);
        assert_eq!(p.since_year, Some(2020));
        assert_eq!(p.popular, [3, 0, 1, 4, 5]);
        assert_eq!(p.latest, [0, 1]);
        assert_eq!(p.upcoming, [5, 3]);
    }

    #[test]
    fn missing_dates_are_popular_only_and_empty_is_not_a_fake_rail() {
        let p = CreditProjection::project([row("A", None, None), row("B", None, Some(1.))], "2026-01-01");
        assert_eq!(p.popular, [1, 0]);
        assert_eq!(p.since_year, None);
        assert!(p.latest.is_empty() && p.upcoming.is_empty());
        assert_eq!(
            CreditProjection::project([], "2026-01-01"),
            CreditProjection::default()
        );
    }

    #[test]
    fn equal_dates_keep_provider_order_in_both_buckets() {
        let p = CreditProjection::project(
            [
                row("A", Some("2026-04-04"), None),
                row("B", Some("2026-04-04"), Some(0.)),
                row("C", Some("2026-04-03"), None),
                row("D", Some("2026-04-03"), None),
            ],
            "2026-04-03",
        );
        assert_eq!(p.upcoming, [0, 1]);
        assert_eq!(p.latest, [2, 3]);
        assert_eq!(p.popular, [0, 1, 2, 3]);
    }
}
