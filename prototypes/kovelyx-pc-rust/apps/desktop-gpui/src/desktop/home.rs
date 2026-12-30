//! Release HomeHeroSection: the underlying catalog is never synthesized in production.
use super::{
    home_index::Shelf,
    view::{button, col, row},
    *,
};
use crate::services::addon_manifests::Installed;
use gpui::{Div, FontWeight, MouseButton, Role, div, linear_color_stop, linear_gradient, px, rgb, rgba};
use nuvio_core::home_catalog::HomeCatalogSettings;
use std::collections::HashSet;
mod feed;
mod hero;
mod hero_meta;
pub(super) use hero_meta::capitalized;
mod pager;
mod progress;
pub(super) use hero::{banner_height, hero, persistent_background, round_button, shows_hero_slot};

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) use hero::hero_background_color;

#[derive(Default)]
pub(super) struct Home {
    pub(super) trailer_preview: trailer::TrailerPreview,
    pub(super) detail_trailer: Option<super::detail_trailer::Modal>,
    pub(super) continue_rows: services::continue_watching::Rows,
    progress: progress::Progress,
    pub(super) continue_resume: Option<super::continue_watching::Resume>,
    pub(super) settings: HomeCatalogSettings,
    catalog_order: Vec<String>,
    shelves: Vec<Shelf>,
    placeholder_since: std::cell::Cell<Option<Instant>>,
    pub(super) skeleton_since: std::cell::Cell<Option<Instant>>,
    metadata_fade: std::cell::RefCell<super::hero_fade::HeroFade>,
    pub(super) slides: Vec<MetaPreview>,
    replacement: Option<(String, Vec<MetaPreview>)>,
    pager: pager::Pager,
    rotation: u64,
    hero_details: hero_meta::Details,
    /// The last color the featured title gave the page.
    swatch: std::cell::Cell<Option<u32>>,
    /// The last Cinematic backdrop, while the next slide's picture is loading.
    backdrop_url: std::cell::RefCell<Option<String>>,
    /// The window is the one in use, and how tall the banner in it is.
    in_front: std::cell::Cell<bool>,
    tall: std::cell::Cell<f32>,
    pub(super) scroll: gpui::ScrollHandle,
    pub(super) rows: super::near::Rows,
    /// Where the page was last drawn, and when it moved there.
    moved: std::cell::Cell<(f32, Option<Instant>)>,
    pub(super) stretch: super::stretch::Stretch,
    pub(super) shelf_scroll: super::home_scroll::HomeScroll,
    pub(super) feed: feed::Feed,
    hero_rails: Vec<Arc<Rail>>,
    pub(super) trailers: bool,
    /// The sound of the trailers behind the featured titles, and of those behind the page of a
    /// title, stays as it was last chosen.
    pub(super) trailer_sound: bool,
    pub(super) page_sound: bool,
    pub(super) complete: bool,
    has_catalog_sources: bool,
    installed: Installed,
    setup_failed: bool,
}
impl Home {
    pub(super) fn reset_banner_details(&mut self) {
        let settings = self.hero_details.settings.take();
        self.hero_details = Default::default();
        self.hero_details.settings = settings;
    }

    pub(super) fn leave_hero_slot(&mut self) {
        self.placeholder_since.set(None);
        *self.metadata_fade.get_mut() = Default::default();
    }

    pub(super) fn cancel_trailers(&mut self) {
        self.detail_trailer = None;
        self.trailer_preview.cancel();
    }
    /// Something of the page is still on its way.
    pub(super) fn is_loading(&self) -> bool {
        self.feed.loading || self.awaits_addons()
    }
    /// Generic placeholders are only needed until we know the catalog layout.
    pub(super) fn awaiting_layout(&self) -> bool {
        self.is_loading() && self.feed.definitions.is_empty() && self.shelves.is_empty()
    }
    /// The addons are the only sources, and none has said yet what it has.
    pub(super) fn awaits_addons(&self) -> bool {
        self.complete && !self.has_catalog_sources && self.installed == Installed::Reading
    }
    fn fail_setup(&mut self) {
        self.setup_failed = true;
        self.feed.loading = false;
    }
    pub(super) fn featured(&self) -> Option<&MetaPreview> {
        self.slides.get(self.pager.index(self.slides.len()))
    }
    pub(super) fn after_featured(&self) -> Option<&MetaPreview> {
        let next = self.pager.index(self.slides.len()) + 1;
        self.slides.get(next % self.slides.len().max(1))
    }
    /// How far the page is from its top, while the banner is at rest in the window in use.
    pub(super) fn rests(&self) -> f32 {
        let still = self.in_front.get() && self.pager.settled(Instant::now());
        if still { self.scrolled() } else { f32::INFINITY }
    }
    /// How far the page is from its top.
    fn scrolled(&self) -> f32 {
        (-f32::from(self.scroll.offset().y)).max(0.)
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        self.shelf_scroll.reset();
    }
}

static PREVIEW_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn preview_epoch() -> u64 {
    PREVIEW_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

// Kotlin Random(seed), used for the upstream deterministic catalog presentation order only.
struct Shuffle {
    v: [u32; 5],
    add: u32,
}
impl Shuffle {
    fn new(seed: i32) -> Self {
        let x = seed as u32;
        let y = (seed >> 31) as u32;
        let mut s = Self {
            v: [x, y, 0, 0, !x],
            add: (x << 10) ^ (y >> 4),
        };
        for _ in 0..64 {
            s.next();
        }
        s
    }
    fn next(&mut self) -> u32 {
        let [x, y, z, w, v] = self.v;
        let t = x ^ (x >> 2);
        let n = t ^ (t << 1) ^ v ^ (v << 4);
        self.v = [y, z, w, v, n];
        self.add = self.add.wrapping_add(362437);
        n.wrapping_add(self.add)
    }
    fn below(&mut self, n: u32) -> usize {
        if n.is_power_of_two() {
            return (self.next() >> (32 - n.ilog2())) as usize;
        }
        loop {
            let bits = self.next() >> 1;
            let r = bits % n;
            if bits.wrapping_sub(r).wrapping_add(n - 1) as i32 >= 0 {
                return r as usize;
            }
        }
    }
}
fn slides(
    rails: &[Arc<Rail>],
    settings: &HomeCatalogSettings,
    current: Option<&MetaPreview>,
) -> Vec<MetaPreview> {
    if !settings.hero_enabled {
        return vec![];
    }
    let mut keys: Vec<_> = rails
        .iter()
        .map(|r| format!("{}|", services::settings::catalog_key(&r.catalog)))
        .collect();
    keys.sort();
    let hash = keys
        .join("|")
        .encode_utf16()
        .fold(0_i32, |h, u| h.wrapping_mul(31).wrapping_add(i32::from(u)));
    let mut rnd = Shuffle::new(hash.wrapping_abs().wrapping_add(1));
    let mut seen = HashSet::new();
    let mut items: Vec<_> = rails
        .iter()
        .flat_map(|r| &r.items)
        .filter(|m| seen.insert(m.stable_key()))
        .collect();
    for i in (1..items.len()).rev() {
        let swap = rnd.below((i + 1) as u32);
        items.swap(i, swap)
    }
    // Adding the other catalog changes the shuffle. Keep the current title
    // in the eight as long as it is still eligible, using its fresh metadata.
    if items.len() > 8
        && let Some(current) = current
        && let Some(at) = items
            .iter()
            .position(|m| m.kind == current.kind && m.id == current.id)
        && at >= 8
    {
        items.swap(at, 7);
    }
    items.into_iter().take(8).cloned().collect()
}
impl Desktop {
    /// What the rows on screen call the title with this id.
    pub(super) fn title_on_home(&self, id: &str) -> String {
        let opened = match &self.page {
            Page::Catalog(rail) => Some(rail),
            _ => None,
        };
        let mut items = self.rails.iter().chain(opened).flat_map(|rail| &rail.items);
        items
            .find(|item| item.id == id)
            .map_or(String::new(), |item| item.name.clone())
    }
}

/// `sectionTitle`: the title the profile gave the row, a server's own, or the catalog's name with
/// what it holds.
pub(super) fn row_title(
    catalog: &services::Catalog,
    settings: &HomeCatalogSettings,
    cx: &gpui::App,
) -> String {
    services::home::custom_title(catalog, settings)
        .unwrap_or_else(|| catalog_name(catalog, settings.show_catalog_type, cx))
}
/// What a catalog is called, with its type when `typed`.
pub(super) fn catalog_name(catalog: &services::Catalog, typed: bool, cx: &gpui::App) -> String {
    use crate::locale::tr;
    let entry = &catalog.entry;
    if let Some(server) = services::media_servers::home::resumed(catalog) {
        return format!("{server} · {}", tr(cx, "servers_resume_row", "Continue watching"));
    }
    let name = match entry.name.trim() {
        "" => catalog.manifest.name.trim(),
        name => name,
    };
    let server = services::media_servers::home::connection(catalog).is_some();
    if server || !typed || entry.kind.is_empty() {
        return name.into();
    }
    let kind = catalog::kind_label(&entry.kind, cx);
    let args = [name, &kind].map(crate::locale_format::Arg::Text);
    crate::locale_format::text(cx, "home_catalog_default_title", "%1$s - %2$s", &args)
}
pub(super) fn padding(width: f32) -> f32 {
    if width >= 1440. {
        32.
    } else if width >= 1024. {
        28.
    } else if width >= 768. {
        24.
    } else {
        16.
    }
}
/// Between the rows of the page.
pub(super) const ROWS_GAP: f32 = 12.;

/// The catalogs and collections in the profile's order, of which only those near the window are drawn.
pub(super) fn rows(a: &Desktop, width: f32, pad: f32, cx: &Context<Player>) -> Vec<Div> {
    let look = super::poster_shelf::measures(a);
    let ahead = a.spatial.page_ahead();
    let mut walk = a.home.rows.walk(&a.home.scroll, ahead, look, ROWS_GAP);
    let placeholder_height = super::poster_shelf::home_height(a);
    let room = super::poster_shelf::Room {
        width,
        pad,
        scrolls: &a.home.shelf_scroll,
        page: &a.home.scroll,
    };
    let collections = &a.home_collections;
    let row = |shelf: &Shelf| match *shelf {
        Shelf::Rail { index, source } => {
            let rail = a.rails.get(index)?;
            walk.row((Arc::as_ptr(rail) as usize, usize::MAX), || {
                let title = row_title(&rail.catalog, &a.home.settings, cx);
                Some(super::poster_shelf::rail(rail, source, title, room, a, cx))
            })
        }
        Shelf::Pending(source) => walk.reserved((0, source), placeholder_height, || {
            pending_row(a, width, pad, Some(source), cx)
        }),
        Shelf::Collection(i) => walk.row((Arc::as_ptr(collections) as usize, i), || {
            super::library::home_collection_row(collections, i, (width, pad), a, cx)
        }),
    };
    a.home.shelves.iter().filter_map(row).collect()
}

pub(super) fn skeleton_row(a: &Desktop, width: f32, pad: f32, cx: &Context<Player>) -> Div {
    pending_row(a, width, pad, None, cx)
}

/// Before the layout arrives, even the header is a placeholder. Once the catalog
/// is known, show its title without any clickable or focusable controls.
fn pending_row(a: &Desktop, width: f32, pad: f32, source: Option<usize>, cx: &Context<Player>) -> Div {
    let since = &a.home.skeleton_since;
    let started = since.get().unwrap_or_else(|| cx.background_executor().now());
    since.set(Some(started));
    let block = move |radius| super::hero_placeholder::skeleton(radius, started, true);
    let style = a.data.as_ref().map(|d| &d.poster);
    let labels = !style.is_some_and(|s| s.hide_labels_enabled);
    let radius = style.map_or(12., |s| s.corner_radius_dp.clamp(0, 32) as f32);
    let look = super::poster_shelf::look(a);
    let (edge, height) = (look.width, look.height);
    let mut posters = div().flex().pl(px(pad)).gap(px(10.)).overflow_hidden();
    for _ in 0..((width - pad).max(0.) / (edge + 10.)) as usize + 2 {
        let mut poster = div()
            .flex_none()
            .w(px(edge))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().h(px(height)).child(block(radius)));
        if labels {
            poster = poster.child(
                div()
                    .w(px(edge * 0.82))
                    .h(px(super::lines::height(15.12, 21.6)))
                    .child(block(6.)),
            );
            if !look.landscape {
                poster = poster.child(
                    div()
                        .w(px(edge * 0.46))
                        .h(px(super::lines::height(11.88, 17.28)))
                        .child(block(6.)),
                );
            }
        }
        posters = posters.child(poster);
    }
    let row = div().flex().flex_none().flex_col().gap(px(10.)).pb(px(12.));
    let row = if let Some(source) = source {
        let catalog = &a.home.feed.definitions[source].catalog;
        row.child(super::poster_shelf::header(
            ("shelf-head", source),
            row_title(catalog, &a.home.settings, cx),
            pad,
            None::<fn(&mut Player, &mut Context<Player>)>,
            a,
            cx,
        ))
    } else {
        row.child(
            div()
                .h(px(32.))
                .pl(px(pad))
                .flex()
                .items_center()
                .child(div().w(px(128.)).h(px(16.)).child(block(6.))),
        )
    };
    row.child(posters)
}

pub(super) fn empty_card(a: &Desktop, pad: f32, cx: &Context<Player>) -> Option<Div> {
    let h = &a.home;
    if h.feed.loading
        || h.awaits_addons()
        || (!h.complete && !h.setup_failed)
        || !a.rails.is_empty()
        || !h.slides.is_empty()
        || a.home_collections.iter().any(|c| !c.folders.is_empty())
    {
        return None;
    }
    let unreachable = !h.has_catalog_sources && h.installed == Installed::Unreachable;
    let failure = h.setup_failed || unreachable || !h.feed.failed.is_empty();
    let no_sources = !h.has_catalog_sources && !failure;
    if !no_sources
        && !unreachable
        && (!h.continue_rows.items.is_empty() || !h.continue_rows.upcoming.is_empty())
    {
        return None;
    }
    let (title, message) = if unreachable {
        (
            crate::locale::tr(cx, "home_load_failed_title", "Could not load Home"),
            crate::locale::tr(cx, "addon_load_manifest_failed", "Unable to load manifest"),
        )
    } else if failure {
        (
            crate::locale::tr(cx, "home_load_failed_title", "Could not load Home"),
            "Some Home catalogs could not be loaded.",
        )
    } else if no_sources {
        (
            crate::locale::tr(cx, "home_empty_no_sources_title", "No sources available"),
            crate::locale::tr(
                cx,
                "home_empty_no_sources_message",
                "No enabled sources are available for Home.",
            ),
        )
    } else {
        (
            crate::locale::tr(cx, "home_empty_no_rows_title", "No catalogs available"),
            crate::locale::tr(
                cx,
                "home_empty_no_rows_message",
                "Your enabled addons do not provide catalogs that can be shown on Home.",
            ),
        )
    };
    let missing = network::missing(a, cx).filter(|_| failure);
    let (title, message) = missing.unwrap_or((title, message));
    let palette = super::shell::colors(a);
    let mut surface = col()
        .p(px(18.))
        .rounded(px(24.))
        .gap(px(8.))
        .bg(rgb(palette.background_card.to_rgb_u32()))
        .child(
            div()
                .lines(18., 24.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(super::view::muted(message).lines(15., 22.));
    if failure {
        let retry = button(
            "retry-home-load",
            crate::locale::tr(cx, "action_retry", "Retry"),
            cx,
            |v, cx| {
                if !v.app().home.feed.loading {
                    v.look_at_network(false, cx);
                    v.ask_addons_again();
                    v.refresh_home(true, cx);
                }
            },
        )
        .mt(px(8.))
        .h(px(52.))
        .rounded(px(16.))
        .flex()
        .items_center()
        .justify_center()
        .bg(rgb(palette.secondary.to_rgb_u32()))
        .text_color(rgb(palette.on_secondary.to_rgb_u32()))
        .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
            if !e.is_held
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
                && !v.app().home.feed.loading
            {
                v.ask_addons_again();
                v.refresh_home(true, cx);
                cx.stop_propagation();
            }
        }));
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let retry = retry.relative().child(
            gpui::canvas(|_, _, _| (), |b, _, _, _| HOME_RETRY_BOUNDS.set(Some(b)))
                .absolute()
                .inset_0(),
        );
        surface = surface.child(retry);
    }
    Some(div().px(px(pad)).child(surface))
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    static HOME_RETRY_BOUNDS: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> =
        const { std::cell::Cell::new(None) };
    static HOME_HERO_DETAILS_BOUNDS: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>> =
        const { std::cell::Cell::new(None) };
}

impl Player {
    /// Swap the artwork and the text together after a catalog refresh.
    pub(super) fn finish_hero_replacement(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if let Some((url, _)) = &a.home.replacement
            && a.artwork.variant_outcome(url, 1920).is_some()
            && let Some((_, slides)) = a.home.replacement.take()
        {
            self.set_home_slides(slides, cx);
        }
    }

    /// The title on screen stays there while it is one of the new ones.
    fn set_home_slides(&mut self, slides: Vec<MetaPreview>, cx: &mut Context<Self>) {
        let a = self.app();
        let home = &mut a.home;
        home.replacement = None;
        let keys = |slides: &[MetaPreview]| slides.iter().map(MetaPreview::stable_key).collect::<Vec<_>>();
        let (old, new) = (keys(&home.slides), keys(&slides));
        let shown = home.featured().map(MetaPreview::stable_key);
        let place = new
            .iter()
            .position(|key| Some(key) == shown.as_ref())
            .unwrap_or(0);
        if matches!(a.page, Page::Section(Section::Home))
            && let Some(cache) = a.data.as_ref().and_then(|d| d.images.as_ref())
            && let Some(before) = home.featured().and_then(hero::picture_of)
            && let Some(next) = slides.get(place).and_then(hero::picture_of)
            && before != next
            && a.artwork.variant_outcome(before, 1920) == Some(true)
            && a.artwork.variant_outcome(next, 1920).is_none()
        {
            a.artwork.warm_background(cache, next.clone(), cx);
            home.replacement = Some((next.clone(), slides));
            return;
        }
        home.slides = slides;
        if old != new {
            home.pager.place(place);
        }
        home.remember_hero();
        self.load_hero_details(cx);
    }
}
pub(super) fn background_mode(raw: &str) -> nuvio_core::meta_screen::MetaScreenBackgroundMode {
    use nuvio_core::meta_screen::MetaScreenBackgroundMode as Mode;
    match raw {
        "Cinematic" => Mode::Cinematic,
        "DominantColor" => Mode::DominantColor,
        _ => Mode::Normal,
    }
}

fn base_background(a: &Desktop) -> u32 {
    if a.appearance.amoled {
        0
    } else {
        super::shell::colors(a).background.to_rgb_u32()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn kotlin_shuffle_is_stable_and_uses_upper_bits() {
        let mut r = Shuffle::new(1);
        let x: Vec<_> = (0..128).map(|_| r.below(7)).collect();
        assert!(x.iter().all(|n| *n < 7));
        let mut r2 = Shuffle::new(1);
        assert_eq!(x[0], r2.below(7));
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod native_fixture {
    use super::*;
    use gpui::{HeadlessAppContext, WindowHandle, size};
    fn action<R>(
        app: &mut HeadlessAppContext,
        w: WindowHandle<Player>,
        call: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(w.into(), |root, _, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, call)
        })
        .unwrap()
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_home_hero_direct_trailer() {
        test_direct_trailer(false);
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_details_direct_trailer() {
        test_direct_trailer(true);
    }

    fn test_direct_trailer(details: bool) {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
        };
        let base =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let fixture = base.join(if details {
            "details-direct-trailer"
        } else {
            "home-hero-trailer"
        });
        let clip = base.join("clip.mp4");
        let bytes = std::fs::read(&clip).unwrap();
        let data = rt()
            .block_on(Host::configured(&fixture, "", "").unwrap().select(1, ""))
            .unwrap();
        let initial_progress = data.db.watch_progress_payload(data.profile).unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let installed = nuvio_addons::parse_manifest(&format!("{url}/manifest.json"),
            r#"{"id":"fixture.hero","name":"Fixture trailer","version":"1.0.0","types":["movie"],"resources":["catalog","meta","stream"],"catalogs":[{"type":"movie","id":"featured","name":"Fixture trailers"}]}"#)
            .unwrap();
        data.addons().install_inspected(installed, true).unwrap();
        data.set_home_trailer_links(!details).unwrap();
        let done = Arc::new(AtomicBool::new(false));
        let network_done = done.clone();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let requests = seen.clone();
        let worker = std::thread::spawn(move || {
            let start = Instant::now();
            while !network_done.load(Ordering::Relaxed) && start.elapsed() < Duration::from_secs(30) {
                let Ok((mut stream, _)) = server.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut req = String::new();
                if reader.read_line(&mut req).unwrap_or_default() == 0 {
                    continue;
                }
                let path = req.split_whitespace().nth(1).unwrap().to_owned();
                requests.lock().unwrap().push(path.clone());
                let mut line = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                let uri = format!("{url}/direct.mp4");
                let json = if path.starts_with("/stream/") {
                    serde_json::json!({"streams":[{"name":"Film","url":uri}]}).to_string()
                } else if path.starts_with("/meta/movie/tt1024") {
                    serde_json::json!({"meta":{"id":"tt1024","type":"movie","name":"Synthetic trailer","trailerStreams":[{"url":uri},{"ytId":"abcdefghijk"}]}}).to_string()
                } else {
                    serde_json::json!({"metas":[{"id":"tt1024","type":"movie","name":"Synthetic trailer"}]})
                        .to_string()
                };
                let (kind, body) = if path == "/direct.mp4" {
                    ("video/mp4", bytes.as_slice())
                } else {
                    ("application/json", json.as_bytes())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(body);
            }
        });
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(576.)), |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    player.start_host(move || Host::configured(&fixture, "", ""), cx);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        app.update_window(win.into(), |_, window, _| window.activate_window())
            .unwrap();
        let wait_for = |app: &mut HeadlessAppContext, label: &str, check: fn(&Desktop) -> bool| {
            let start = Instant::now();
            loop {
                app.run_until_parked();
                app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                    .unwrap();
                if action(app, win, |p, _| check(p.desktop.as_ref().unwrap())) {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(10), "{label}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let open_card = |app: &mut HeadlessAppContext| {
            action(app, win, |p, cx| {
                p.app().series_ui.page_scroll.scroll_to_bottom();
                cx.notify();
            });
            app.update_window(win.into(), |_, w, cx| {
                let position = gpui::point(px(148.), px(460.));
                w.simulate_mouse_move(position, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: gpui::MouseButton::Left,
                        position,
                        modifiers: Default::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        button: gpui::MouseButton::Left,
                        position,
                        modifiers: Default::default(),
                        click_count: 1,
                    }),
                    cx,
                );
            })
            .unwrap();
            wait_for(app, "clicking the Details trailer card opens the modal", |a| {
                a.home.detail_trailer.is_some()
            });
        };
        if details {
            wait_for(&mut app, "Home is ready", |a| {
                a.data.is_some() && matches!(a.page, Page::Section(Section::Home))
            });
            action(&mut app, win, |p, cx| {
                p.open_details("movie".into(), "tt1024".into(), cx)
            });
            wait_for(
                &mut app,
                "Details loads real provider trailers",
                |a| matches!(&a.page, Page::Details(m) if m.trailers.len() == 2),
            );
            assert!(
                !seen.lock().unwrap().iter().any(|path| path == "/direct.mp4"),
                "Details must be explicit, not autoplay"
            );
            open_card(&mut app);
        }
        let wait_preview = |app: &mut HeadlessAppContext| {
            let start = Instant::now();
            loop {
                app.run_until_parked();
                let state = app
                    .update_window(win.into(), |root, w, cx| {
                        w.draw(cx).clear(cx);
                        let p = root.downcast::<Player>().ok().unwrap().read(cx);
                        let a = p.desktop.as_ref().unwrap();
                        (
                            w.is_window_active(),
                            a.home.slides.len(),
                            a.home.trailer_preview.key.is_some(),
                            a.home.trailer_preview.commands.is_some(),
                            a.home.trailer_preview.frame.is_some(),
                            (
                                a.home.trailer_preview.playback.position_ms,
                                a.home.trailer_preview.playback.volume_level,
                            ),
                        )
                    })
                    .unwrap();
                // Only a trailer that was asked for has its sound.
                let volume = if details { 1. } else { 0. };
                if state.4 && state.5.0 > 300 && state.5.1 == volume {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(12),
                    "Home trailer state: {state:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_preview(&mut app);
        let verify = |p: &mut Player, _cx: &mut Context<Player>| {
            assert!(p.commands.is_none());
            assert!(p.output.frame.is_none());
            let preview = &p.app().home.trailer_preview;
            assert!(preview.muted != details && preview.file.is_some());
        };
        action(&mut app, win, verify);
        if details {
            let image = app.capture_screenshot(win.into()).unwrap();
            assert!(
                image.get_pixel(500, 300).0[..3].iter().any(|c| *c > 35),
                "native preview video is painted"
            );
            image.save(base.join("details-direct-trailer.png")).unwrap();
            let temp_path = action(&mut app, win, |p, _| {
                p.app()
                    .home
                    .trailer_preview
                    .file
                    .as_ref()
                    .unwrap()
                    .path()
                    .to_owned()
            });
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            })
            .unwrap();
            wait_for(&mut app, "Escape closes only the trailer", |a| {
                matches!(a.page, Page::Details(_))
                    && a.home.detail_trailer.is_none()
                    && a.home.trailer_preview.frame.is_none()
            });
            assert!(!temp_path.exists(), "modal teardown removes preview media");
            open_card(&mut app);
            wait_preview(&mut app);
            action(&mut app, win, |p, cx| {
                let Page::Details(meta) = p.app().page.clone() else {
                    panic!("expected Details")
                };
                p.streams(meta, "tt1024".into(), cx);
            });
            wait_for(
                &mut app,
                "Streams is still available and dismisses trailer decoding",
                |a| {
                    matches!(&a.page, Page::Streams { rows, .. } if !rows.is_empty())
                        && a.home.detail_trailer.is_none()
                        && a.home.trailer_preview.file.is_none()
                        && a.home.trailer_preview.frame.is_none()
                },
            );
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            })
            .unwrap();
            wait_for(&mut app, "Streams returns to Details", |a| {
                matches!(a.page, Page::Details(_))
            });
            assert_eq!(
                data.db.watch_progress_payload(data.profile).unwrap(),
                initial_progress
            );
            done.store(true, Ordering::Relaxed);
            worker.join().unwrap();
            return;
        }
        let capture = app.capture_screenshot(win.into()).unwrap();
        assert_ne!(capture.get_pixel(800, 200).0, [13, 13, 13, 255]);
        capture.save(base.join("home-direct-trailer.png")).unwrap();
        assert!(seen.lock().unwrap().iter().any(|path| path == "/direct.mp4"));

        action(&mut app, win, |p, cx| {
            p.app().home.slides.push(MetaPreview {
                id: "tt2048".into(),
                kind: "movie".into(),
                name: "Synthetic title without a direct trailer".into(),
                ..Default::default()
            });
            p.slide(1, cx);
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        action(&mut app, win, |p, _| {
            let trailer = &p.app().home.trailer_preview;
            assert!(trailer.commands.is_none() && trailer.file.is_none() && trailer.frame.is_none());
        });
        action(&mut app, win, |p, cx| p.slide(-1, cx));
        wait_preview(&mut app);
        action(&mut app, win, |p, cx| p.section(Section::Settings, cx));
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        action(&mut app, win, |p, _| {
            let preview = &p.app().home.trailer_preview;
            assert!(preview.commands.is_none() && preview.file.is_none() && preview.frame.is_none());
        });
        action(&mut app, win, |p, cx| p.section(Section::Home, cx));
        wait_preview(&mut app);
        action(&mut app, win, |p, cx| {
            p.open_config(
                nuvio_core::PlayerInitConfig {
                    source_url: clip.to_string_lossy().into_owned(),
                    ..Default::default()
                },
                "Independent local foreground media".into(),
                cx,
            );
            assert!(p.commands.is_some(), "foreground player still available");
            let preview = &p.app().home.trailer_preview;
            assert!(preview.commands.is_none() && preview.file.is_none() && preview.frame.is_none());
            p.stop(cx);
        });
        assert_eq!(
            data.db.watch_progress_payload(data.profile).unwrap(),
            initial_progress
        );
        done.store(true, Ordering::Relaxed);
        worker.join().unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_home_retry_recovers_to_hero_details() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            sync::atomic::{AtomicBool, Ordering},
        };
        let base =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let server = format!("http://{}", socket.local_addr().unwrap());
        let recovering = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (healthy, stop) = (recovering.clone(), done.clone());
        let worker = std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let Ok((mut client, _)) = socket.accept() else {
                    std::thread::sleep(Duration::from_millis(6));
                    continue;
                };
                client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&client);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let route = line.split_whitespace().nth(1).unwrap().to_string();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                }
                let (status, body) = match route.as_str() {
                    "/catalog/movie/featured.json" if !healthy.load(Ordering::Acquire) => ("200 OK", "{"),
                    "/catalog/movie/featured.json" => (
                        "200 OK",
                        r#"{"metas":[{"id":"tt0000043","type":"movie","name":"Recovered hero"}]}"#,
                    ),
                    "/meta/movie/tt0000043.json" => (
                        "200 OK",
                        r#"{"meta":{"id":"tt0000043","type":"movie","name":"Recovered Details","description":"Local fixture only."}}"#,
                    ),
                    _ => ("404 Not Found", "{}"),
                };
                let _ = write!(
                    client,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let host = Host::Local(db);
        let fixture = rt().block_on(host.select(1, "")).unwrap();
        let manifest = nuvio_addons::parse_manifest(
            &format!("{server}/manifest.json"),
            r#"{
            "id":"fixture.recovery","name":"Local Recovery","version":"1.0.0","types":["movie"],
            "resources":["catalog","meta"],"catalogs":[{"type":"movie","id":"featured","name":"Recovery"}]
        }"#,
        )
        .unwrap();
        fixture.addons().install_inspected(manifest, true).unwrap();
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(720.)), move |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Ok(host), cx);
                    v
                })
            })
            .unwrap();
        let wait_for = |app: &mut HeadlessAppContext, check: fn(&Desktop) -> bool| {
            let start = Instant::now();
            loop {
                app.run_until_parked();
                if action(app, win, |v, _| v.desktop.as_ref().is_some_and(check)) {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(8),
                    "Timed out in Home recovery fixture"
                );
                std::thread::sleep(Duration::from_millis(8));
            }
        };
        let click = |app: &mut HeadlessAppContext, b: gpui::Bounds<gpui::Pixels>| {
            let position = gpui::point(b.left() + b.size.width * 0.5, b.top() + b.size.height * 0.5);
            app.update_window(win.into(), |_, w, cx| {
                w.simulate_mouse_move(position, cx);
                w.draw(cx).clear(cx);
                w.dispatch_event(
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                        first_mouse: false,
                    }),
                    cx,
                );
                w.dispatch_event(
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            })
            .unwrap();
        };
        wait_for(&mut app, |a| {
            !a.home.feed.loading && a.home.feed.failed.len() == 1 && a.rails.is_empty()
        });
        app.update_window(win.into(), |_, w, cx| {
            w.simulate_mouse_move(gpui::point(px(1000.), px(703.)), cx);
            w.draw(cx).clear(cx);
        })
        .unwrap();
        app.capture_screenshot(win.into())
            .unwrap()
            .save(base.join("home-retry-failure.png"))
            .unwrap();
        recovering.store(true, Ordering::Release);
        click(
            &mut app,
            HOME_RETRY_BOUNDS
                .get()
                .expect("failed Home has a native Retry button"),
        );
        wait_for(&mut app, |a| {
            !a.home.feed.loading
                && a.home.feed.failed.is_empty()
                && a.home.slides.iter().any(|m| m.id == "tt0000043")
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.advance_clock(Duration::from_millis(350));
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        click(
            &mut app,
            HOME_HERO_DETAILS_BOUNDS
                .get()
                .expect("recovered Hero has a Details button"),
        );
        wait_for(&mut app, |a| {
            !a.loading && matches!(&a.page, Page::Details(m) if m.name == "Recovered Details")
        });
        done.store(true, Ordering::Release);
        worker.join().unwrap();
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_home_progressive_and_route_cancellation() {
        let scratch =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = scratch.join("progressive-home");
        std::fs::create_dir_all(&root).unwrap();
        let prep = rt()
            .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
            .unwrap();
        let (release, gate) = std::sync::mpsc::channel();
        let slow = services::home::fixture::source(&prep, "fixture.slow", "Slow", Some(gate));
        let fast = services::home::fixture::source(&prep, "fixture.fast", "Fast", None);
        let (finish, last_gate) = std::sync::mpsc::channel();
        let last = services::home::fixture::source(&prep, "fixture.last", "Last", Some(last_gate));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(1120.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.start_host(move || Host::configured(&root, "", ""), cx);
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        app.update_window(win.into(), |_, w, cx| {
            w.activate_window();
            w.simulate_mouse_move(gpui::point(px(990.), px(550.)), cx)
        })
        .unwrap();
        let wait_for = |app: &mut HeadlessAppContext, count| {
            let start = Instant::now();
            loop {
                app.run_until_parked();
                if action(app, win, |v, _| v.app().rails.len() == count) {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "expected {count} ready shelves"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for(&mut app, 1);
        action(&mut app, win, |v, _| {
            let a = v.app();
            assert!(a.home.feed.loading);
            assert_eq!(a.home.featured().unwrap().id, "tt-Fast");
            assert_eq!(a.rails[0].catalog.manifest.id, "fixture.fast");
            assert!(
                a.home
                    .hero_rails
                    .iter()
                    .any(|hero| Arc::ptr_eq(&a.rails[0], hero))
            );
            assert_eq!(
                a.home.shelves,
                [
                    Shelf::Pending(0),
                    Shelf::Rail { index: 0, source: 1 },
                    Shelf::Pending(2)
                ]
            );
        });
        let focused = |app: &mut HeadlessAppContext| {
            app.update_window(win.into(), |root, w, cx| {
                w.draw(cx).clear(cx);
                let v = root.downcast::<Player>().ok().unwrap().read(cx);
                let a = v.desktop.as_ref().unwrap();
                let id = a.spatial.selected(w).unwrap_or_default();
                let y = a.spatial.focused_center(w).unwrap_or_default().y - a.home.scroll.offset().y;
                (id, y)
            })
            .unwrap()
        };
        // Go down from the banner. Pending rows have no navigation targets.
        let mut before = focused(&mut app);
        for _ in 0..3 {
            if before.0.ends_with(":tt-Fast") {
                break;
            }
            app.update_window(win.into(), |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("down").unwrap(), cx)
            })
            .unwrap();
            app.run_until_parked();
            before = focused(&mut app);
        }
        assert!(before.0.ends_with(":tt-Fast"), "{before:?}");
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("home-progressive.png"))
            .unwrap();

        release.send(()).unwrap();
        wait_for(&mut app, 2);
        let after = focused(&mut app);
        assert_eq!(before.0, after.0);
        assert!(
            (f32::from(before.1 - after.1)).abs() <= 1.,
            "{before:?} -> {after:?}"
        );

        action(&mut app, win, |v, cx| v.section(Section::Library, cx));
        finish.send(()).unwrap();
        wait_for(&mut app, 3);
        fast.join().unwrap();
        slow.join().unwrap();
        last.join().unwrap();
        assert!(action(&mut app, win, |v, _| {
            matches!(v.app().page, Page::Section(Section::Library))
        }));
    }
}
