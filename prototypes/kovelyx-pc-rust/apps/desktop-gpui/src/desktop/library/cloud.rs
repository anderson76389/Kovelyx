//! The Cloud tab of the Library: what the connected accounts keep, and the files to play from it
//! (`CloudLibraryRow`, `CloudLibraryFilePicker`).
use super::{
    downloads::Ready,
    saved::{PAD, icon, icon_button},
};
use crate::{
    desktop::{
        dropdown::{Dropdown, chip},
        *,
    },
    locale::tr,
    locale_format::{Arg, text},
    services::{
        Data, Result,
        cloud_library::{Availability, CloudFileTicket, CloudTarget, Inventory, Item, Provider},
    },
};
use gpui::{Div, FontWeight, Role, div, prelude::*, px, relative, rgb, rgba, svg};
use nuvio_engines::cloud_library::{CloudLibraryItemType as Kind, CloudListingOrigins};
use nuvio_net::target_guard::LocalTargetGuard;
use nuvio_trackers::ContinueWatchingItem;
use std::rc::Rc;

const TYPES: [Kind; 4] = [Kind::Torrent, Kind::Usenet, Kind::WebDownload, Kind::File];
/// `surfaceContainerLow`.
const CARD: u32 = 0x1d1b20;
/// A file can be played for half an hour after the account named it.
const FRESH: Duration = Duration::from_secs(25 * 60);

#[derive(Default)]
pub(super) struct View {
    availability: Option<Availability>,
    /// Tells the accounts from others, to notice a change.
    accounts: u64,
    inventory: Option<Inventory>,
    read: Option<Instant>,
    /// The accounts are being asked, or did not answer at all.
    asking: bool,
    failed: Option<String>,
    run: u64,
    provider: Option<&'static str>,
    kind: Option<Kind>,
    selected: Option<(usize, usize)>,
    rows: Rc<poster_grid::Rows>,
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    fixture_origin: Option<String>,
}

impl View {
    /// Whether the file is one of those on this page.
    fn owns_ticket(&self, ticket: &Arc<CloudFileTicket>) -> bool {
        let providers = self.inventory.iter().flat_map(|found| &found.providers);
        providers.flat_map(|provider| &provider.items).any(|item| {
            let mut own = (0..item.files.len()).filter_map(|n| item.playback_ticket(n));
            own.any(|own| Arc::ptr_eq(&own, ticket))
        })
    }
    fn chosen(&self) -> Option<&Item> {
        let (provider, item) = self.selected?;
        let provider = self.inventory.as_ref()?.providers.get(provider)?;
        provider.items.get(item)
    }
    pub(super) fn dismiss_files(&mut self) -> bool {
        self.selected.take().is_some()
    }
    /// The accounts the filter leaves, with their place in the inventory.
    fn providers(&self) -> impl Iterator<Item = (usize, &Provider)> {
        let all = self.inventory.iter().flat_map(|found| found.providers.iter());
        all.enumerate()
            .filter(|(_, provider)| self.provider.is_none_or(|chosen| chosen == provider.name))
    }
    fn kinds(&self) -> Vec<Kind> {
        let mut kinds = TYPES.to_vec();
        kinds.retain(|kind| {
            self.providers()
                .any(|(_, provider)| provider.items.iter().any(|item| item.kind == *kind))
        });
        kinds
    }
    /// The type to show: the chosen one while something has it.
    fn kind(&self) -> Option<Kind> {
        self.kind.filter(|kind| self.kinds().contains(kind))
    }
}

/// The files of an entry that can be played, with their place in it.
fn playable(item: &Item) -> Vec<(usize, Arc<CloudFileTicket>)> {
    let tickets = (0..item.files.len()).filter_map(|n| Some((n, item.playback_ticket(n)?)));
    tickets.collect()
}

/// Where a cloud file starts.
enum Start {
    /// Where it was left, if it was watched before.
    Kept,
    At(i64, Option<f32>),
    Over,
}

/// None when the service gives no link for it.
async fn open(data: Data, ticket: Arc<CloudFileTicket>, start: Start) -> Result<Option<Ready>> {
    let Some(media) = ticket.open(data.clone()).await else {
        return Ok(None);
    };
    let (position, fraction) = match start {
        Start::Kept => {
            let kept = data.resume(&media.session)?;
            (kept.position_ms.unwrap_or_default(), kept.progress_fraction)
        }
        Start::At(position, fraction) => (position, fraction),
        Start::Over => (0, None),
    };
    let cfg = nuvio_core::PlayerInitConfig {
        source_url: media.url,
        initial_position_ms: position,
        initial_progress_fraction: fraction,
        ..Default::default()
    };
    Ready::new(data, media.session, cfg).map(Some)
}

impl Player {
    /// `ensureCloudLibraryLoaded`: what was read stays while the accounts are the same.
    pub(super) fn open_cloud_library(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let view = &mut a.library_display.cloud_view;
        view.selected = None;
        view.run += 1;
        let run = view.run;
        let read = rt().spawn(async move { data.cloud_accounts() });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let view = &mut a.library_display.cloud_view;
                if view.run != run {
                    return;
                }
                let (availability, accounts) = read
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or((Availability::Locked, 0));
                let known = view.accounts == accounts && view.read.is_some_and(|read| read.elapsed() < FRESH);
                view.availability = Some(availability);
                view.accounts = accounts;
                if availability != Availability::Connected {
                    view.inventory = None;
                } else if !known || view.failed.is_some() {
                    v.fetch_cloud_library(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn play_cloud_file(&mut self, ticket: Arc<CloudFileTicket>, cx: &mut Context<Self>) {
        let a = self.app();
        let here = matches!(a.page, Page::Section(Section::Library));
        if a.loading || !here || !a.library_display.cloud_view.owns_ticket(&ticket) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        self.job(open(data, ticket, Start::Kept), cx, Self::start_cloud_file);
    }

    fn start_cloud_file(&mut self, ready: Option<Ready>, cx: &mut Context<Self>) {
        if let Some(ready) = ready {
            return self.play_ready(ready, cx);
        }
        let failed = tr(cx, "cloud_library_play_failed", "Couldn't play this cloud file.");
        self.app().notify(failed.into());
        cx.notify();
    }

    /// `playCloudContinueWatching`.
    pub(in crate::desktop) fn continue_cloud_file(
        &mut self,
        item: ContinueWatchingItem,
        restart: bool,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        let known = a.library_display.cloud_view.inventory.clone();
        let find = async move {
            let found = data
                .cloud_target(&item.parent_meta_id, &item.video_id, known)
                .await;
            let ticket = match found.unwrap_or(CloudTarget::Missing) {
                CloudTarget::Found(ticket) => ticket,
                other => return Ok(Err(other)),
            };
            let start = if restart {
                Start::Over
            } else {
                Start::At(item.resume_position_ms, item.resume_progress_fraction)
            };
            Ok(Ok(open(data, ticket, start).await?))
        };
        self.job(find, cx, |v, found, cx| {
            let why = match found {
                Ok(ready) => return v.start_cloud_file(ready, cx),
                Err(CloudTarget::Disabled) => {
                    tr(cx, "cloud_library_play_disabled", "Cloud library is off.").to_owned()
                }
                Err(CloudTarget::NotConnected(Some(name))) => text(
                    cx,
                    "cloud_library_play_provider_not_connected",
                    "%1$s is not connected.",
                    &[Arg::Text(name)],
                ),
                Err(CloudTarget::NotConnected(None)) => {
                    let english = "Cloud service is not connected.";
                    tr(cx, "cloud_library_play_not_connected", english).to_owned()
                }
                Err(_) => return v.start_cloud_file(None, cx),
            };
            v.app().notify(why);
            cx.notify();
        });
    }

    fn fetch_cloud_library(&mut self, cx: &mut Context<Self>) {
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        if let Some(origin) = self.app().library_display.cloud_view.fixture_origin.clone() {
            let origins =
                CloudListingOrigins::literal_loopback(&origin).expect("a literal test loopback origin");
            let guard = LocalTargetGuard::with_source(Arc::new(move || vec![origin.clone()]));
            self.fetch_cloud_inventory(origins, guard, cx);
            return;
        }
        self.fetch_cloud_inventory(CloudListingOrigins::default(), LocalTargetGuard::new(), cx)
    }

    fn fetch_cloud_inventory(
        &mut self,
        origins: CloudListingOrigins,
        guard: Arc<LocalTargetGuard>,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let view = &mut a.library_display.cloud_view;
        if view.asking || view.availability != Some(Availability::Connected) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        view.run += 1;
        view.asking = true;
        view.failed = None;
        let run = view.run;
        let read = rt().spawn(async move { data.cloud_inventory(origins, guard).await });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let view = &mut a.library_display.cloud_view;
                view.asking = false;
                if view.run != run {
                    // The tab was opened again meanwhile, perhaps with other accounts.
                    return v.open_cloud_library(cx);
                }
                view.selected = None;
                match read.unwrap_or_else(|_| Err(String::new())) {
                    Ok(inventory) => {
                        view.inventory = Some(inventory);
                        view.read = Some(Instant::now());
                    }
                    Err(why) => view.failed = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn kind_name(kind: Kind, cx: &gpui::App) -> &'static str {
    match kind {
        Kind::Torrent => tr(cx, "cloud_library_type_torrents", "Torrents"),
        Kind::Usenet => tr(cx, "cloud_library_type_usenet", "Usenet"),
        Kind::WebDownload => tr(cx, "cloud_library_type_web", "Web"),
        Kind::File => tr(cx, "cloud_library_type_files", "Files"),
    }
}

fn query_key(raw: &str) -> String {
    raw.trim()
        .chars()
        .take(256)
        .flat_map(char::to_lowercase)
        .collect()
}

fn matches_item(item: &Item, folded: &str) -> bool {
    folded.is_empty()
        || item.name.to_lowercase().contains(folded)
        || item.files.iter().any(|name| name.to_lowercase().contains(folded))
}

/// `formatCloudBytes`, with the unit's key and English name.
fn in_units(bytes: u64) -> (String, &'static str, &'static str) {
    const KIB: f64 = 1024.;
    let n = bytes as f64;
    let part = |unit: f64| format!("{:.1}", (n / unit * 10.).trunc() / 10.);
    match n {
        n if n >= KIB * KIB * KIB => (part(KIB * KIB * KIB), "unit_bytes_gb", "GB"),
        n if n >= KIB * KIB => (part(KIB * KIB), "unit_bytes_mb", "MB"),
        n if n >= KIB => (part(KIB), "unit_bytes_kb", "KB"),
        _ => (bytes.to_string(), "unit_bytes_b", "B"),
    }
}
pub(super) fn size(bytes: u64, cx: &gpui::App) -> String {
    let (number, key, english) = in_units(bytes);
    let unit = match key {
        "unit_bytes_gb" => tr(cx, "unit_bytes_gb", "GB"),
        "unit_bytes_mb" => tr(cx, "unit_bytes_mb", "MB"),
        "unit_bytes_kb" => tr(cx, "unit_bytes_kb", "KB"),
        _ => tr(cx, "unit_bytes_b", english),
    };
    format!("{number} {unit}")
}

/// What the account says about the entry, its size and how far it got.
fn status_parts(item: &Item, size: impl Fn(u64) -> String) -> Vec<String> {
    let status = item.status.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let status = status.map(|raw| {
        let words = raw.replace('_', " ").to_lowercase();
        let mut letters = words.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        first.chain(letters).collect()
    });
    status
        .into_iter()
        .chain(item.size.map(size))
        .chain(item.progress_percent.map(|percent| format!("{percent}%")))
        .collect()
}

fn no_files(cx: &gpui::App) -> &'static str {
    tr(cx, "cloud_library_no_playable_files", "No playable files")
}

/// Material's own type sizes, which these cards keep.
fn line(size: f32, tall: f32) -> Div {
    div().lines(size * 1.08, tall * 1.08)
}
fn faint(size: f32) -> Div {
    line(size, 16.).text_color(rgb(dialog::MUTED))
}
fn strong() -> Div {
    line(14., 20.)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(dialog::TEXT))
}

fn skeleton(a: &Desktop, cx: &Context<Player>) -> Vec<Div> {
    let since = &a.home.skeleton_since;
    let started = since.get().unwrap_or_else(|| cx.background_executor().now());
    since.set(Some(started));
    let block = |radius| hero_placeholder::skeleton(radius, started, true);
    let chip = |width: f32| div().w(px(width)).h(px(36.)).child(block(12.));
    let bar = |share: f32, tall: f32| div().w(relative(share)).h(px(tall)).child(block(6.));
    let row = || {
        let copy = div()
            .flex_1()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(bar(0.74, 18.))
            .child(bar(0.9, 14.))
            .child(bar(0.52, 12.));
        div().px(px(12.)).py(px(6.)).child(
            div()
                .flex()
                .items_start()
                .rounded(px(12.))
                .bg(rgb(CARD))
                .px(px(14.))
                .py(px(12.))
                .child(copy)
                .child(div().flex_none().size(px(48.)).child(block(24.))),
        )
    };
    let chips = div()
        .flex()
        .gap(px(8.))
        .px(px(PAD))
        .child(chip(112.))
        .child(chip(92.));
    std::iter::once(chips).chain((0..3).map(|_| row())).collect()
}

fn page() -> Div {
    div().flex().flex_col().gap(px(12.))
}
fn padded(card: Div) -> Div {
    div().px(px(PAD)).child(card)
}

pub(super) fn view(view: &View, a: &Desktop, cx: &Context<Player>) -> Div {
    let settings = |v: &mut Player, cx: &mut Context<Player>| v.open_setting("Connected services", cx);
    match view.availability {
        None => return page().children(skeleton(a, cx)),
        Some(Availability::Disabled) => {
            let message = "Turn on Cloud library in Connected Services settings to browse files from connected accounts.";
            let card = state_card::card(
                tr(cx, "cloud_library_disabled_title", "Cloud library is off"),
                tr(cx, "cloud_library_disabled_message", message),
                a,
            );
            let label = tr(cx, "cloud_library_disabled_action", "Open Connected Services");
            let card = state_card::with_action(card, "cloud-settings", label, a, cx, settings);
            return page().child(padded(card));
        }
        Some(found @ (Availability::Disconnected | Availability::Locked)) => {
            let message = "Connect an account in Connected Services settings to browse playable files from your cloud library.";
            let message = if found == Availability::Locked {
                "Unlock the credential store of the system to reach the connected accounts."
            } else {
                tr(cx, "cloud_library_connect_message", message)
            };
            let title = tr(cx, "cloud_library_connect_title", "No cloud account connected");
            let card = state_card::card(title, message, a);
            let label = tr(cx, "cloud_library_connect_action", "Connect account");
            let card = state_card::with_action(card, "cloud-settings", label, a, cx, settings);
            return page().child(padded(card));
        }
        Some(Availability::Connected) => {}
    }
    if let Some(item) = view.chosen() {
        return page().child(files(item, a, cx));
    }
    if view.inventory.is_none() && view.failed.is_none() {
        return page().children(skeleton(a, cx));
    }
    if !a.home.feed.loading {
        a.home.skeleton_since.set(None);
    }
    page()
        .child(toolbar(view, a, cx))
        .child(search(a, cx))
        .children(entries(view, a, cx))
}

fn toolbar(view: &View, a: &Desktop, cx: &Context<Player>) -> Div {
    let every = tr(cx, "cloud_library_provider_all", "All");
    let mut names = vec![None];
    let known = view.inventory.iter().flat_map(|found| &found.providers);
    names.extend(known.map(|provider| Some(provider.name)));
    let accounts = Dropdown {
        id: "cloud-provider",
        name: tr(cx, "cloud_library_select_provider", "Select Provider"),
        label: view.provider.unwrap_or(every).into(),
        options: names
            .iter()
            .map(|name| (name.unwrap_or(every).to_owned(), *name == view.provider))
            .collect(),
        enabled: names.len() > 1,
        fill: false,
    };
    let every = tr(cx, "cloud_library_type_all", "All");
    let now = view.kind();
    let mut kinds = vec![None];
    kinds.extend(view.kinds().into_iter().map(Some));
    let named = |kind: Option<Kind>| kind.map_or(every, |kind| kind_name(kind, cx)).to_owned();
    let types = Dropdown {
        id: "cloud-kind",
        name: tr(cx, "cloud_library_select_type", "Select Type"),
        label: named(now),
        options: kinds.iter().map(|kind| (named(*kind), *kind == now)).collect(),
        enabled: kinds.len() > 1,
        fill: false,
    };
    let chips = div()
        .id("cloud-filters")
        .flex_1()
        .min_w_0()
        .flex()
        .gap(px(8.))
        .overflow_x_scroll()
        .steer(gpui::Axis::Horizontal, cx)
        .restrict_scroll_to_axis()
        .child(chip(accounts, a, cx, move |v, n, cx| {
            let view = &mut v.app().library_display.cloud_view;
            (view.provider, view.kind) = (names[n], None);
            cx.notify();
        }))
        .child(chip(types, a, cx, move |v, n, cx| {
            v.app().library_display.cloud_view.kind = kinds[n];
            cx.notify();
        }));
    let refresh = icon_button(
        "cloud-refresh",
        tr(cx, "cloud_library_refresh", "Refresh cloud library"),
        icon("nav-refresh", dialog::MUTED),
        a,
        cx,
        Player::fetch_cloud_library,
    );
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(PAD))
        .child(chips)
        .child(refresh)
}

fn search(a: &Desktop, cx: &Context<Player>) -> Div {
    let label = tr(cx, "cloud_library_search_label", "Search cloud library");
    let typing = a.fields.focus == Some(Field::CloudLibrarySearch);
    let filled = !a.fields.cloud_library_search.is_empty();
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let input = super::super::view::input(Field::CloudLibrarySearch, "cloud-library-search", label, a, cx)
        .w_full()
        .max_w_full()
        .h(px(56.))
        .py(px(if typing { 14. } else { 15. }))
        .pl(px(if typing { 51. } else { 52. }))
        .when(filled, |input| input.pr(px(52.)))
        .rounded(px(12.))
        .bg(rgba(0))
        .border_1()
        .border_color(rgb(0x252a2a))
        .when(typing, |input| input.border_2().border_color(rgb(accent)));
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let input = input.relative().child(fixture::mark("search"));
    let glass = div()
        .absolute()
        .left_0()
        .top_0()
        .w(px(48.))
        .h(px(56.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon("nav-search", dialog::MUTED));
    let clear = filled.then(|| {
        let label = tr(cx, "compose_search_clear", "Clear search");
        let clear = |v: &mut Player, cx: &mut Context<Player>| {
            let a = v.app();
            a.fields.cloud_library_search.clear();
            a.fields.focus_on(Field::CloudLibrarySearch);
            cx.notify();
        };
        let glyph = icon("nav-close", dialog::MUTED);
        let button = icon_button("cloud-search-clear", label, glyph, a, cx, clear);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let button = button.child(fixture::mark("clear"));
        div().absolute().right_0().top(px(4.)).child(button)
    });
    div()
        .relative()
        .mx(px(PAD))
        .my(px(8.))
        .child(input)
        .child(glass)
        .children(clear)
}

/// The accounts that did not answer, and what the others have.
fn entries(view: &View, a: &Desktop, cx: &Context<Player>) -> Vec<Div> {
    let query = query_key(&a.fields.cloud_library_search);
    let kind = view.kind();
    let retry = |card: Div, n: usize| {
        let again = |v: &mut Player, cx: &mut Context<Player>| v.fetch_cloud_library(cx);
        padded(state_card::with_retry(card, ("cloud-retry", n), a, cx, again))
    };
    let failure = |name: &str, why: String| {
        let title = "Couldn't load %1$s cloud library";
        let title = text(cx, "cloud_library_load_failed", title, &[Arg::Text(name)]);
        state_card::card(title, why, a)
    };
    let unavailable = |name: &str| {
        let words = "Cloud library is not available for %1$s.";
        text(
            cx,
            "cloud_library_provider_unavailable",
            words,
            &[Arg::Text(name)],
        )
    };
    let mut parts = Vec::new();
    for (n, provider) in view.providers() {
        if provider.unavailable && provider.items.is_empty() {
            parts.push(retry(failure(provider.name, unavailable(provider.name)), n));
        }
    }
    if let Some(why) = &view.failed {
        let all = tr(cx, "library_source_cloud", "Cloud");
        parts.push(retry(failure(all, why.clone()), usize::MAX));
        return parts;
    }
    let shown: Vec<((usize, usize), &Provider, &Item)> = view
        .providers()
        .flat_map(|(place, provider)| {
            let items = provider.items.iter().enumerate();
            items.map(move |(n, item)| ((place, n), provider, item))
        })
        .filter(|(_, _, item)| kind.is_none_or(|kind| kind == item.kind) && matches_item(item, &query))
        .collect();
    if shown.is_empty() {
        if view.asking {
            parts.extend(skeleton(a, cx));
        } else if parts.is_empty() {
            let filtered = view.provider.is_some() || kind.is_some() || !query.is_empty();
            parts.push(if filtered {
                let message = "No playable cloud files match the current filters.";
                padded(state_card::card(
                    tr(cx, "cloud_library_no_matches_title", "No matching files"),
                    tr(cx, "cloud_library_no_matches_message", message),
                    a,
                ))
            } else {
                let message = "No playable files were found in your connected cloud accounts.";
                let card = state_card::card(
                    tr(cx, "cloud_library_empty_title", "Nothing here yet"),
                    tr(cx, "cloud_library_empty_message", message),
                    a,
                );
                retry(card, usize::MAX)
            });
        }
        return parts;
    }
    let list = poster_grid::Grid {
        id: "cloud-entries",
        count: shown.len(),
        columns: 1,
        width: f32::from(a.library_scroll.bounds().size.width),
        estimate: 95.,
        page: &a.library_scroll,
    };
    let cell = |n: usize| {
        let (place, provider, item) = shown[n];
        entry(place, provider, item, a, cx).into_any_element()
    };
    parts.push(view.rows.draw(list, cell, cx).0);
    parts
}

fn entry(
    (provider, n): (usize, usize),
    account: &Provider,
    item: &Item,
    a: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let files = playable(item);
    let file = match files.as_slice() {
        [] => no_files(cx).to_owned(),
        [(only, _)] => item.files[*only].clone(),
        several => {
            let count = Arg::Number(several.len() as i32);
            text(
                cx,
                "cloud_library_playable_file_count",
                "%1$d playable files",
                &[count],
            )
        }
    };
    let about = [account.name, kind_name(item.kind, cx), &file].join(" • ");
    let mut status = status_parts(item, |bytes| size(bytes, cx));
    if status.is_empty() {
        status.push(if files.is_empty() {
            no_files(cx).into()
        } else {
            tr(cx, "cloud_library_status_ready", "Ready to play").into()
        });
    }
    let copy = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(strong().truncate().child(item.name.clone()))
        .child(faint(12.).truncate().child(about))
        .child(
            faint(11.)
                .font_weight(FontWeight::MEDIUM)
                .truncate()
                .child(status.join(" • ")),
        );
    let play = (!files.is_empty()).then(|| {
        div()
            .flex_none()
            .size(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .child(icon("material:play", dialog::TEXT))
    });
    let progress = item.progress_percent.filter(|percent| *percent < 100);
    let id = provider * 10_000 + n;
    let mut card = div()
        .id(("cloud-entry", id))
        .aria_label(item.name.clone())
        .flex()
        .flex_col()
        .gap(px(8.))
        .w_full()
        .rounded(px(12.))
        .bg(rgb(CARD))
        .px(px(14.))
        .py(px(12.))
        .child(div().flex().items_start().child(copy).children(play))
        .children(progress.map(|percent| progress_bar(percent, a)));
    if !files.is_empty() {
        let first = files[0].1.clone();
        let several = files.len() > 1;
        let open = Rc::new(move |v: &mut Player, cx: &mut Context<Player>| {
            let a = v.app();
            a.fields.blur_cloud_library_search();
            if several {
                a.library_display.cloud_view.selected = Some((provider, n));
                a.library_scroll.set_offset(Default::default());
            } else {
                v.play_cloud_file(first.clone(), cx);
            }
            cx.notify();
        });
        let clicked = open.clone();
        card = card
            .role(Role::Button)
            .cursor_pointer()
            .hover(|card| card.bg(rgb(0x2d2b30)))
            .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
        card = spatial::target(card, format!("cloud-entry:{id}"), a, cx, move |v, cx| open(v, cx));
    }
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let card = if item.progress_percent == Some(41) {
        card.child(fixture::mark("second-page-result"))
    } else if matches_item(item, "playback proof") {
        card.child(fixture::mark("playback-proof-result"))
    } else if files.len() > 1 {
        card.child(fixture::mark("several-files-result"))
    } else {
        card
    };
    div().w_full().px(px(12.)).py(px(6.)).child(card)
}

/// Material's own: the track starts after a gap and ends in a dot.
fn progress_bar(percent: u8, a: &Desktop) -> Div {
    let palette = shell::colors(a);
    let accent = rgb(palette.secondary.to_rgb_u32());
    let done = f32::from(percent) / 100.;
    let bar = || div().h(px(4.)).rounded(px(2.));
    div()
        .relative()
        .flex()
        .gap(px(4.))
        .h(px(4.))
        .child(bar().flex_none().w(relative(done)).bg(accent))
        .child(
            bar()
                .flex_1()
                .min_w_0()
                .bg(rgb(palette.background_card.to_rgb_u32())),
        )
        .child(bar().absolute().right_0().w(px(4.)).bg(accent))
}

fn files(item: &Item, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let back = icon_button(
        "cloud-back",
        tr(cx, "action_back", "Back"),
        icon("nav-back", dialog::TEXT),
        a,
        cx,
        |v, cx| {
            let a = v.app();
            a.cancel();
            a.library_display.cloud_view.selected = None;
            cx.notify();
        },
    );
    let title = tr(cx, "cloud_library_file_picker_title", "Choose a file to play");
    let head = div().flex().items_center().gap(px(8.)).child(back).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(strong().truncate().child(item.name.clone()))
            .child(faint(12.).child(title)),
    );
    let found = playable(item);
    let none = found.is_empty().then(|| {
        let message = "This item does not expose a playable video file.";
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(strong().font_weight(FontWeight::MEDIUM).child(tr(
                cx,
                "cloud_library_no_files_title",
                "No playable files",
            )))
            .child(line(14., 20.).text_color(rgb(dialog::MUTED)).child(tr(
                cx,
                "cloud_library_no_files_message",
                message,
            )))
    });
    let rows = found.into_iter().map(|(n, ticket)| {
        let name = item.files[n].clone();
        let bytes = item.sizes.get(n).copied().flatten();
        let play = move |v: &mut Player, cx: &mut Context<Player>| v.play_cloud_file(ticket.clone(), cx);
        let clicked = play.clone();
        let title = line(14., 20.)
            .flex()
            .items_start()
            .gap(px(10.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                svg()
                    .path("nav-file")
                    .flex_none()
                    .mt(px(2.))
                    .size(px(18.))
                    .text_color(rgb(accent)),
            )
            .child(div().flex_1().min_w_0().child(name.clone()));
        let about = div()
            .flex()
            .items_center()
            .justify_between()
            .child(faint(12.).child(bytes.map(|bytes| size(bytes, cx)).unwrap_or_default()))
            .child(icon("material:play", accent));
        let label = tr(cx, "cloud_library_play_file", "Play file");
        let row = div()
            .id(("cloud-play-file", n))
            .role(Role::Button)
            .aria_label(format!("{label}: {name}"))
            .cursor_pointer()
            .flex()
            .flex_col()
            .gap(px(10.))
            .w_full()
            .rounded(px(8.))
            .bg(rgba(0x2b293094))
            .hover(|row| row.bg(rgb(0x37353c)))
            .px(px(14.))
            .py(px(12.))
            .text_color(rgb(dialog::TEXT))
            .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
            .child(title)
            .child(about);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let row = row.child(fixture::mark("play"));
        spatial::target(row, format!("cloud-file:{n}"), a, cx, play)
    });
    div().px(px(12.)).py(px(6.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(12.))
            .bg(rgb(CARD))
            .px(px(14.))
            .py(px(12.))
            .child(head)
            .children(none)
            .children(rows),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_cut_and_not_rounded() {
        assert_eq!(in_units(0).0, "0");
        assert_eq!(in_units(1_536).0, "1.5");
        assert_eq!(in_units(5 * 1024 * 1024 * 1024 - 1).0, "4.9");
        assert_eq!(in_units(1_023).1, "unit_bytes_b");
        assert_eq!(in_units(1024 * 1024).1, "unit_bytes_mb");
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod fixture {
    use super::*;
    use gpui::{HeadlessAppContext, WindowHandle, size};
    use nuvio_engines::debrid::{PREMIUMIZE_ID, TORBOX_ID, settings::keys};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    const TORBOX_TOKEN: &str = "generated-torbox-inventory-token";
    const PREMIUMIZE_TOKEN: &str = "generated-premiumize-inventory-token";

    struct ProviderFixture {
        origin: String,
        count: Arc<AtomicUsize>,
        done: Arc<AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for ProviderFixture {
        fn drop(&mut self) {
            self.done.store(true, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                worker.join().unwrap();
            }
        }
    }

    fn server() -> ProviderFixture {
        server_with_entries(false)
    }

    fn server_with_entries(second_page_match: bool) -> ProviderFixture {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (seen, quit) = (count.clone(), done.clone());
        let worker = std::thread::spawn(move || {
            while !quit.load(Ordering::Acquire) {
                let Ok((mut stream, _)) = socket.accept() else {
                    std::thread::sleep(Duration::from_millis(6));
                    continue;
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or_default() == 0 {
                    continue;
                }
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                let mut token = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or_default() == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some((key, value)) = line.split_once(':')
                        && key.eq_ignore_ascii_case("authorization")
                    {
                        token = value.trim().to_owned();
                    }
                }
                seen.fetch_add(1, Ordering::Relaxed);
                let (status, body) = if token == format!("Bearer {TORBOX_TOKEN}")
                    && path.starts_with("/v1/api/")
                    && path.contains("/mylist?")
                {
                    let records = if second_page_match && path.starts_with("/v1/api/torrents/") {
                        let mut rows: Vec<_> = (0..35)
                            .map(|id| {
                                serde_json::json!({
                                    "id":id+1, "name":format!("A entry {id:02}"), "status":"ready",
                                    "files":[{"id":2,"name":"Generated movie.mp4"}]
                                })
                            })
                            .collect();
                        rows.push(serde_json::json!({"id":90,"name":"Z collection",
                            "status":"downloading","progress":0.41,
                            "files":[{"id":2,"name":"Rare scene.mp4"},{"id":3,"name":"Text notes"}]}));
                        rows.push(serde_json::json!({"id":91,"name":"Z finished","status":"ready",
                            "files":[{"id":2,"name":"Rare scene.mp4"},{"id":3,"name":"Rare ending.mp4"}]}));
                        serde_json::Value::Array(rows)
                    } else if path.starts_with("/v1/api/torrents/") {
                        serde_json::json!([{"id":11,"name":format!("Fixture torrent {TORBOX_TOKEN}"),"status":"ready",
                            "files":[{"id":2,"name":"Generated movie.mp4","size":80000}]}])
                    } else {
                        serde_json::json!([])
                    };
                    (
                        "200 OK",
                        serde_json::json!({"success":true,"data":records}).to_string(),
                    )
                } else if token == format!("Bearer {PREMIUMIZE_TOKEN}") && path == "/api/item/listall" {
                    (
                        "200 OK",
                        serde_json::json!({"status":"success","files":[{
                            "id":"12","name":"Premiumize file.mp4","size":6000,
                            "link":"https://fixture.invalid/private?token=never-display"
                        }]})
                        .to_string(),
                    )
                } else {
                    ("401 Unauthorized", "{}".into())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        ProviderFixture {
            origin,
            count,
            done,
            worker: Some(worker),
        }
    }

    include!("cloud_search_fixture.rs");
    include!("cloud_playback_fixture.rs");

    fn action<R>(
        app: &mut HeadlessAppContext,
        win: WindowHandle<Player>,
        f: impl FnOnce(&mut Player, &mut Context<Player>) -> R,
    ) -> R {
        app.update_window(win.into(), |root, _, cx| {
            root.downcast::<Player>().ok().unwrap().update(cx, f)
        })
        .unwrap()
    }

    #[track_caller]
    fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, f: impl Fn(&mut Player) -> bool) {
        let started = Instant::now();
        loop {
            app.run_until_parked();
            if action(app, win, |v, _| f(v)) {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "Cloud Library didn't settle: {:?}",
                action(app, win, |v, _| v.app().notice.clone())
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with native fonts and offline fixtures"]
    fn real_desktop_cloud_library_authenticated_inventory() {
        let base =
            std::path::PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let root = base.join("native-cloud-inventory");
        let fixture = server();
        let data = rt()
            .block_on(Host::configured(&root, "", "").unwrap().select(1, ""))
            .unwrap();
        let peer = crate::services::library::test_profile_data(data.db.clone(), 2).unwrap();
        let key = |id| nuvio_storage::profile_setting_key(&keys::provider_api_key(id), data.profile);
        data.db.set_setting(&key(TORBOX_ID), TORBOX_TOKEN).unwrap();
        data.db
            .set_setting(&key(PREMIUMIZE_ID), PREMIUMIZE_TOKEN)
            .unwrap();
        assert_eq!(
            peer.cloud_inventory_availability().unwrap(),
            Availability::Disconnected
        );
        let origins = CloudListingOrigins::literal_loopback(&fixture.origin).unwrap();
        assert!(CloudListingOrigins::literal_loopback("https://fixture.invalid").is_none());
        let allowed = fixture.origin.clone();
        let guard = LocalTargetGuard::with_source(Arc::new(move || vec![allowed.clone()]));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(640.)), move |w, cx| {
                cx.new(|cx| {
                    let mut view = Player::new(w, cx);
                    view.start_host(move || Host::configured(&root, "", ""), cx);
                    view
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        wait(&mut app, win, |v| v.app().data.is_some() && !v.app().loading);
        let origin = fixture.origin.clone();
        action(&mut app, win, |v, cx| {
            v.app().library_display.cloud_view.fixture_origin = Some(origin);
            v.section(Section::Library, cx);
            v.library_tab(super::super::saved::Tab::Cloud, cx);
        });
        wait(&mut app, win, |v| {
            v.app().library_display.cloud_view.inventory.is_some()
        });
        assert_eq!(fixture.count.load(Ordering::Acquire), 4);
        action(&mut app, win, |v, _| {
            let view = &mut v.app().library_display.cloud_view;
            let inventory = view.inventory.as_ref().unwrap();
            assert!(
                inventory
                    .providers
                    .iter()
                    .all(|p| !p.unavailable && p.items.len() == 1)
            );
            let torbox = inventory.providers.iter().find(|p| p.name == "TorBox").unwrap();
            assert_eq!(torbox.items[0].name, "Fixture torrent [hidden]");
            assert_eq!(torbox.items[0].files, ["Generated movie.mp4"]);
            view.provider = Some("TorBox");
            view.kind = Some(Kind::Torrent);
        });
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        app.capture_screenshot(win.into())
            .unwrap()
            .save(base.join("cloud-library-inventory.png"))
            .unwrap();
        action(&mut app, win, |v, cx| v.section(Section::Home, cx));

        data.db
            .set_setting(&key(PREMIUMIZE_ID), "wrong-fixture-token")
            .unwrap();
        let refreshed = rt()
            .block_on(data.cloud_inventory(origins.clone(), guard.clone()))
            .unwrap();
        assert!(
            refreshed
                .providers
                .iter()
                .any(|p| p.name == "Premiumize" && p.unavailable && p.items.is_empty())
        );
        data.db
            .set_setting(
                &nuvio_storage::profile_setting_key(keys::CLOUD_LIBRARY_ENABLED, data.profile),
                "false",
            )
            .unwrap();
        let requests = fixture.count.load(Ordering::Acquire);
        assert!(rt().block_on(data.cloud_inventory(origins, guard)).is_err());
        assert_eq!(fixture.count.load(Ordering::Acquire), requests);
    }
}
