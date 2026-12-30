//! Device-local controls on Settings → Advanced.
use super::controls::{Look, Row, Slider, section};
use super::*;
use crate::services::{
    disk::{Clear, Sizes},
    performance::{MIB, Performance, REFRESH},
};

pub(super) const TITLE: &str = "Performance & Cache";
const PRELOAD: &str = "Preload catalogs on startup";
const INSTANT: &str = "Instant Home";
const INTERVAL: &str = "Catalog refresh";
const DISK: &str = "Image disk cache";
const MEMORY: &str = "Image memory cache";

pub(super) fn search(cloud: bool) -> impl Iterator<Item = &'static str> {
    [
        PRELOAD,
        INSTANT,
        INTERVAL,
        DISK,
        MEMORY,
        "Refresh Home now",
        "Clear all caches",
    ]
    .into_iter()
    .filter(move |name| cloud || *name != PRELOAD)
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * MIB {
        let gib = bytes as f64 / (1024 * MIB) as f64;
        if gib.fract() == 0. {
            format!("{gib:.0} GiB")
        } else {
            format!("{gib:.2} GiB")
        }
    } else if bytes >= MIB {
        format!("{:.0} MiB", bytes as f64 / MIB as f64)
    } else if bytes > 0 {
        format!("{} KiB", bytes.div_ceil(1024))
    } else {
        "0 B".into()
    }
}

pub(super) fn controls(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(data) = &a.data else {
        return p;
    };
    let prefs = data.performance;
    let mut rows = Vec::new();
    if matches!(a.host, Some(Host::Cloud(..))) {
        rows.push(Row::switch("preload-catalogs", PRELOAD,
            "Check this profile’s catalogs while the profile picker is open if you used it last and it has no PIN.",
            prefs.preload, |on,v,cx| v.adjust_performance(|p| p.preload = on,cx)));
    }
    rows.push(Row::switch(
        "instant-home",
        INSTANT,
        "Show saved addon rows immediately. Changed rows update when you scroll away or return to Home.",
        prefs.instant,
        |on, v, cx| v.adjust_performance(|p| p.instant = on, cx),
    ));
    if prefs.instant {
        rows.push(Row::slider(
            "catalog-refresh",
            INTERVAL,
            "How long to use saved rows before checking for changes when you open Home.",
            Slider::new(
                prefs.refresh as f32,
                0.0..=(REFRESH.len() - 1) as f32,
                1.,
                |n, _| REFRESH[n as usize].0.to_owned(),
                |n, v, cx| v.adjust_performance(|p| p.refresh = n as usize, cx),
            )
            .looks(Look::Beside),
        ));
    }
    rows.push(Row::slider(
        "image-budget",
        DISK,
        "Shared by this account’s profiles. The active hero images have priority.",
        Slider::new(
            prefs.disk_mib as f32,
            256.0..=10240.,
            256.,
            |mib, _| size(mib as u64 * MIB),
            |mib, v, cx| v.adjust_performance(|p| p.disk_mib = mib as u32, cx),
        )
        .looks(Look::Beside),
    ));
    rows.push(Row::slider(
        "decoded-budget",
        MEMORY,
        "Keep decoded images ready for reuse. Visible images can exceed this limit.",
        Slider::new(
            prefs.memory_mib as f32,
            64.0..=1024.,
            32.,
            |mib, _| size(mib as u64 * MIB),
            |mib, v, cx| v.adjust_performance(|p| p.memory_mib = mib as u32, cx),
        )
        .looks(Look::Beside),
    ));
    rows.push(
        Row::open(
            "refresh-home",
            "Refresh Home now",
            "Check every Home catalog, even in manual mode.",
            |v, cx| {
                v.refresh_home(true, cx);
                v.app().notify("Refreshing Home…".into());
            },
        )
        .enabled(!a.home.feed.loading),
    );
    rows.push(
        Row::open(
            "performance-defaults",
            "Restore performance defaults",
            "Reset these settings and remove saved Instant Home rows.",
            |v, cx| v.adjust_performance(|p| *p = Performance::default(), cx),
        )
        .enabled(prefs != Performance::default()),
    );

    let clear =
        |id: &'static str, title: &'static str, about: &'static str, what: Clear, bytes: fn(Sizes) -> u64| {
            let value = a
                .native_settings
                .cache_sizes
                .map_or_else(|| "…".to_owned(), |s| size(bytes(s)));
            Row::open(id, title, about, move |v, cx| v.clear_performance_cache(what, cx))
                .value(value)
                .enabled(!a.loading)
        };
    let storage = vec![
        clear(
            "clear-images",
            "Clear cached images",
            "Artwork shared by this account’s profiles.",
            Clear::Images,
            |s| s.images,
        ),
        clear(
            "clear-catalogs",
            "Clear Home catalogs",
            "Saved rows and hero slides for this profile.",
            Clear::Catalogs,
            |s| s.catalogs,
        ),
        clear(
            "clear-details",
            "Clear metadata and ratings",
            "Saved title details and external ratings for this profile.",
            Clear::Metadata,
            |s| s.metadata,
        ),
        clear(
            "clear-all-performance",
            "Clear all caches",
            "Clear the three caches above. Downloads, watch history and settings stay intact.",
            Clear::All,
            |s| s.images + s.catalogs + s.metadata,
        ),
    ];
    p.child(section(TITLE.to_uppercase(), rows, a, cx))
        .child(section("DISK USAGE", storage, a, cx))
}

impl Player {
    fn adjust_performance(&mut self, edit: impl FnOnce(&mut Performance), cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = &mut a.data else {
            return;
        };
        let old = data.performance;
        let mut prefs = old;
        edit(&mut prefs);
        if prefs == old {
            return;
        }
        if let Err(error) = data.save_performance(prefs) {
            a.notify(error);
            cx.notify();
            return;
        }
        a.artwork.memory_budget(prefs.memory_mib, cx);
        let data = data.clone();
        let toggle = old.instant != prefs.instant;
        if toggle || old.disk_mib != prefs.disk_mib {
            let rows = a.home.feed.current_rows();
            self.update_cache_sizes(
                data,
                move |data| {
                    if toggle {
                        data.change_snapshots(rows)?;
                    }
                    if prefs.disk_mib < old.disk_mib
                        && let Some(cache) = &data.images
                    {
                        cache.evict_to_budget();
                    }
                    Ok(())
                },
                cx,
            );
        }
        if toggle {
            self.publish_home_rows();
        }
        cx.notify();
    }

    fn clear_performance_cache(&mut self, what: Clear, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        if matches!(what, Clear::Images | Clear::All) {
            a.artwork.clear(cx);
            a.artwork.memory_budget(data.performance.memory_mib, cx);
        }
        if matches!(what, Clear::Metadata | Clear::All) {
            a.home.reset_banner_details();
        }
        self.update_cache_sizes(data, move |data| data.clear_cache(what), cx);
    }

    fn update_cache_sizes(
        &mut self,
        data: Data,
        work: impl FnOnce(&Data) -> std::io::Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.app().native_settings.cache_sizes = None;
        self.job(
            async move {
                tokio::task::spawn_blocking(move || {
                    work(&data).map_err(|e| e.to_string())?;
                    Ok(data.cache_sizes())
                })
                .await
                .map_err(|e| e.to_string())?
            },
            cx,
            |v, sizes, _| v.app().native_settings.cache_sizes = Some(sizes),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_steps_and_usage_have_distinct_labels() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1), "1 KiB");
        assert_eq!(size(160 * MIB), "160 MiB");
        assert_eq!(size(1024 * MIB), "1 GiB");
        assert_eq!(size(1280 * MIB), "1.25 GiB");
        assert_eq!(size(10240 * MIB), "10 GiB");
    }
}
