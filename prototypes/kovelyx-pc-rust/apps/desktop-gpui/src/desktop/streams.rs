//! Release StreamsPanel: a left identity panel, selectable provider tabs and real stream groups.
use super::{
    view::{col, muted, row},
    *,
};
use crate::services::settings::{StreamAppearance, StreamBadgePlacement};
use crate::services::stream_search::{Group, State};
use gpui::{AnimationExt, Div, FontWeight, ObjectFit, Role, SharedString, div, px, rgb, rgba};
use nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_ID;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

mod actions;
mod backdrop;
mod badges;
mod open;
mod shimmer;
pub(super) mod status;
mod text;

pub(super) use actions::{Consent, overlay};
pub(super) use badges::{
    color as badge_color, image as badge_image, playing as playing_badges, row as badge_row,
};
pub(super) use text::label as stream_label;

#[derive(Default)]
pub(super) struct Attempt {
    pub automatic: bool,
    pub transcode: bool,
}

pub(super) type Route = status::RouteStamp<MetaDetails, nuvio_storage::Database>;

fn route_stamp(a: &Desktop, meta: &Arc<MetaDetails>, video: &str) -> Option<Route> {
    let d = a.data.as_ref()?;
    Some(Route::new(a.generation, meta, video, &d.db, d.profile))
}

pub(super) fn route_matches(a: &Desktop, stamp: &Route) -> bool {
    let Some(d) = a.data.as_ref() else { return false };
    let Page::Streams { meta, video, .. } = &a.page else {
        return false;
    };
    stamp.matches(a.generation, meta, video, &d.db, d.profile)
}

fn action_stamp(a: &Desktop, meta: &Arc<MetaDetails>, video: &str) -> Option<Route> {
    if a.loading {
        return None;
    }
    route_stamp(a, meta, video)
}

#[derive(Clone)]
pub(super) struct BoundRow {
    route: Route,
    witness: status::RowWitness<StreamItem>,
}

impl BoundRow {
    fn new(
        a: &Desktop,
        meta: &Arc<MetaDetails>,
        video: &str,
        index: usize,
        stream: &Arc<StreamItem>,
    ) -> Option<Self> {
        Some(Self {
            route: action_stamp(a, meta, video)?,
            witness: status::RowWitness::new(index, stream.clone()),
        })
    }

    pub(super) fn current<'a>(
        &self,
        a: &'a Desktop,
        require_menu: bool,
    ) -> Option<(&'a Arc<MetaDetails>, &'a str, &'a Arc<StreamItem>)> {
        if !route_matches(a, &self.route) {
            return None;
        }
        let Page::Streams { meta, video, rows } = &a.page else {
            return None;
        };
        let row = self.witness.current(rows, a.loading, a.stream_menu, require_menu)?;
        Some((meta, video, row))
    }
}

const VIRTUAL_THRESHOLD: usize = 40;

/// What belongs to the title on screen besides its results.
#[derive(Default)]
pub(super) struct PageState {
    consent: Option<Consent>,
    menu_at: gpui::Point<gpui::Pixels>,
    menu_focus: Option<gpui::FocusHandle>,
    resume: Option<Resume>,
    /// Chosen as the filter once, when its results show up.
    provider: Option<String>,
    /// The result the player has open, or had last.
    pub(super) playing: Option<StreamItem>,
    pub(super) opened: Option<failed_source::Opened>,
    pub(super) badges: player_badges::PlayerBadges,
    /// Playback started by itself, so Back from it does not stop at the list.
    replaced: bool,
    /// The player goes on to this, so nobody is asked whether it is a rewatch.
    pub(super) goes_on: bool,
    /// The player the next stream was asked to open in.
    pub(super) asked: Option<services::external_player::Which>,
    /// What another player waits for.
    pub(super) step: Option<&'static str>,
}
impl PageState {
    pub(super) fn waiting_for_consent(&self) -> bool {
        self.consent.is_some()
    }
}

/// Where playback of the title on screen starts.
pub(super) struct Resume {
    position_ms: i64,
    fraction: Option<f32>,
    provider: Option<String>,
}
impl Resume {
    /// The stored progress, or what Continue Watching opened the title with.
    fn new(
        point: services::last_link::ResumePoint,
        launch: Option<&super::continue_watching::Resume>,
        meta: &MetaDetails,
        video: &str,
    ) -> Self {
        let mut resume = Self {
            position_ms: point.at.position_ms.unwrap_or_default(),
            fraction: point.at.progress_fraction,
            provider: point.provider,
        };
        if let Some(launch) = launch.filter(|launch| launch.parent == meta.id && launch.video == video) {
            if launch.restart {
                (resume.position_ms, resume.fraction) = (0, None);
            } else if launch.party || resume.position_ms <= 0 && resume.fraction.is_none() {
                resume.position_ms = launch.position;
                resume.fraction = launch.fraction.filter(|_| launch.position <= 0);
            }
        }
        resume
    }

    /// `streams_resume_from_percent` over `streams_resume_from_time`.
    fn text(&self, cx: &gpui::App) -> Option<String> {
        if let Some(fraction) = self.fraction.filter(|f| f.is_finite() && *f > 0.) {
            let percent = (fraction * 100.).round() as i32;
            return Some(crate::locale_format::text(
                cx,
                "streams_resume_from_percent",
                "Resume from %1$d%",
                &[crate::locale_format::Arg::Number(percent)],
            ));
        }
        (self.position_ms > 0).then(|| {
            crate::locale_format::text(
                cx,
                "streams_resume_from_time",
                "Resume from %1$s",
                &[crate::locale_format::Arg::Text(&playback_clock(self.position_ms))],
            )
        })
    }
}

/// `Long.toPlaybackClock`: `h:mm:ss`, or `m:ss` under an hour.
fn playback_clock(position_ms: i64) -> String {
    let seconds = position_ms.max(0) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// What a result needs before the player can open it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Opening {
    Debrid,
    Usenet,
    Engine,
}
impl Opening {
    /// `None` for a link that plays as it is.
    pub(super) fn of(row: &StreamItem, data: &Data) -> Option<Self> {
        if services::network_source(row).is_some() {
            None
        } else if services::usenet::Access::is_private_row(row) {
            Some(Self::Usenet)
        } else if data.asks_debrid(row) {
            Some(Self::Debrid)
        } else {
            Some(Self::Engine)
        }
    }
}

/// `streamLoadingMessage`: the screen covers the list while a match is looked for or prepared.
fn opening_message(a: &Desktop, cx: &gpui::App) -> Option<SharedString> {
    let say = |key, english| Some(crate::locale::tr(cx, key, english).into());
    let preparing = || {
        let torrent = super::torrents::opening(a, None, cx).and_then(|(said, _)| said);
        torrent
            .map(SharedString::from)
            .or_else(|| say("player_loading_preparing", "Preparing stream…"))
    };
    if let Some(step) = a.stream_page.step.filter(|_| a.loading) {
        return say(step, "Loading subtitles from addons…");
    }
    match (a.stream_opening.filter(|_| a.loading), &a.auto_stream) {
        (Some(Opening::Debrid), _) => say("debrid_resolving_stream", "Resolving debrid stream"),
        (Some(Opening::Usenet), _) => say("usenet_opening", "Opening Usenet stream…"),
        (Some(Opening::Engine), _) => preparing(),
        (None, Some(run)) if run.opening() => preparing(),
        (None, Some(_)) => say("streams_finding_source", "Finding stream source"),
        (None, None) => None,
    }
}

/// How much of a logo shows before the stream has come in.
const LOGO_WAITS: f32 = 0.18;

/// `OpeningOverlay` as `StreamLoadingScreen` shows it: the artwork under a black gradient and the
/// title's logo or name, pulsing, with the status below. The page's own Back button stays on top.
///
/// `entering` waits before the logo appears, as it does over the list: a quick start never shows it.
pub(super) fn opening_scene(
    m: &MetaDetails,
    a: &Desktop,
    (width, height): (f32, f32),
    message: Option<SharedString>,
    progress: Option<f32>,
    entering: bool,
    cx: &Context<Player>,
) -> Div {
    let images = a.data.as_ref().and_then(|d| d.images.as_ref());
    let mut scene = div()
        .relative()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .bg(rgb(0));
    if let Some((cache, url)) = images.zip(m.background.as_ref().or(m.poster.as_ref())) {
        scene = scene.child(
            a.artwork
                .panel(cache.clone(), url.clone(), 1920, 0.)
                .absolute()
                .inset_0()
                .size_full(),
        );
        // 30, 60, 80 and 90 % black at 0, 35, 70 and 100 %.
        let stops = [(0., 0.3), (0.35, 0.6), (0.7, 0.8), (1., 0.9)];
        scene = scene.child(shade::down(0, &stops, 0.));
    }
    let still = cx.reduce_motion();
    let (wide, tall) = ((width - 48.).min(320.), (height * 0.4).min(180.));
    let logo = images
        .zip(a.artwork.logo_url(m.logo.as_ref(), 640))
        .map(|(cache, url)| {
            let logo = || {
                a.artwork
                    .middle_logo(cache.clone(), url.clone(), 640)
                    .w(px(wide))
                    .h(px(tall))
            };
            let Some(progress) = progress else {
                return div().child(logo());
            };
            // The logo fills from the left as the stream comes in.
            let filled = div()
                .absolute()
                .left_0()
                .top_0()
                .h_full()
                .w(px(wide * progress))
                .overflow_hidden()
                .child(logo());
            div()
                .relative()
                .child(div().opacity(LOGO_WAITS).child(logo()))
                .child(filled)
        });
    let named = logo.is_none();
    let art = div()
        .flex()
        .items_center()
        .justify_center()
        .when(!named, |art| art.w(px(wide)).h(px(tall)))
        .children(logo)
        .when(named, |art| {
            art.px(px(24.))
                .text_center()
                .text_size(px(if width <= 600. { 30. } else { 42. }))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(rgb(0xffffff))
                .child(m.name.clone())
        });
    // Over the list it fades in after 400 ms, over 700 ms. Then it breathes: GPUI cannot scale an
    // element, so the opacity does it.
    let art = if still {
        art.into_any_element()
    } else if entering {
        art.with_animation(
            "stream-opening-art",
            gpui::Animation::new(Duration::from_millis(1100)),
            |art, elapsed| art.opacity(((elapsed * 1100. - 400.) / 700.).clamp(0., 1.)),
        )
        .into_any_element()
    } else {
        art.with_animation(
            "player-opening-art",
            gpui::Animation::new(Duration::from_millis(4000)).repeat(),
            |art, turn| art.opacity(1. - 0.25 * (1. - (2. * turn - 1.).abs())),
        )
        .into_any_element()
    };
    scene.child(
        div()
            .absolute()
            .inset_0()
            .px(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(art)
            .child(
                div()
                    .mt(px(16.))
                    .mb(px(-56.))
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(0xffffffb8))
                    .flex_col()
                    .justify_center()
                    .children(message)
                    .children(progress.filter(|_| named).map(|progress| {
                        let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
                        super::torrents::bar(240., 4., progress, accent).mt(px(10.))
                    })),
            ),
    )
}

/// `streamSourceName`: scraper results name their own source, addon results their addon.
fn source_name(result: &StreamItem) -> &str {
    result
        .source_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(&result.addon_name)
}

/// One provider with its rows, by index into the page's flat list.
struct Section {
    id: String,
    name: String,
    loading: bool,
    /// `buildStreamSectionRenderModels`: sources by name, rows in the provider's order.
    sources: Vec<(String, Vec<usize>)>,
}
impl Section {
    fn new(id: String, name: String, loading: bool, rows: &[Arc<StreamItem>], indices: Vec<usize>) -> Self {
        let mut sources: Vec<(String, Vec<usize>)> = Vec::new();
        for index in indices {
            let name = source_name(&rows[index]);
            match sources.iter_mut().find(|(known, _)| known == name) {
                Some((_, rows)) => rows.push(index),
                None => sources.push((name.to_owned(), vec![index])),
            }
        }
        sources.sort_by_cached_key(|(name, _)| name.to_lowercase());
        Self {
            id,
            name,
            loading,
            sources,
        }
    }
    /// `ProviderFilterRow`: only providers that returned streams or are still loading.
    fn listed(&self) -> bool {
        self.loading || !self.sources.is_empty()
    }
}

#[derive(Default)]
struct Grouping {
    sections: Vec<Section>,
}
impl Grouping {
    /// `groups` describes `rows` in the same order. Pages opened with ready results have none, and
    /// their rows are grouped by addon name instead.
    fn new(rows: &[Arc<StreamItem>], groups: &[Group]) -> Self {
        if !groups.is_empty() && groups.iter().map(|group| group.streams.len()).sum::<usize>() == rows.len() {
            let mut start = 0;
            let sections = groups.iter().map(|group| {
                let indices = (start..start + group.streams.len()).collect();
                start += group.streams.len();
                Section::new(group.id.clone(), group.name.clone(), group.loading, rows, indices)
            });
            return Self {
                sections: sections.collect(),
            };
        }
        let mut names: Vec<(&str, Vec<usize>)> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            match names.iter_mut().find(|(name, _)| *name == row.addon_name) {
                Some((_, indices)) => indices.push(index),
                None => names.push((&row.addon_name, vec![index])),
            }
        }
        Self {
            sections: names
                .into_iter()
                .map(|(name, indices)| Section::new(name.into(), name.into(), false, rows, indices))
                .collect(),
        }
    }
    fn selected(&self, id: Option<&str>) -> Option<usize> {
        let id = id?;
        self.sections
            .iter()
            .position(|section| section.id == id && section.listed())
    }
    fn loading(&self, selected: Option<usize>) -> bool {
        self.sections
            .iter()
            .enumerate()
            .any(|(index, section)| section.loading && selected.is_none_or(|only| only == index))
    }
    fn entries(&self, selected: Option<usize>) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (group, section) in self.sections.iter().enumerate() {
            if !section.listed() || selected.is_some_and(|only| only != group) {
                continue;
            }
            // The chosen filter already names the provider.
            if selected.is_none() {
                entries.push(Entry::Heading(group));
            }
            for (source, (_, rows)) in section.sources.iter().enumerate() {
                if section.sources.len() > 1 {
                    entries.push(Entry::Source(group, source));
                }
                entries.extend(rows.iter().copied().map(Entry::Result));
            }
        }
        if self.loading(selected) && entries.iter().any(|entry| matches!(entry, Entry::Result(_))) {
            entries.push(Entry::Checking);
        }
        entries
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Entry {
    Heading(usize),
    Source(usize, usize),
    Result(usize),
    /// `streams_checking_more_addons`, below the results while more may come.
    Checking,
}

struct Viewport {
    selected: Option<usize>,
    entries: Vec<Entry>,
    row_order: Vec<usize>,
    row_positions: HashMap<usize, (usize, usize)>,
    list: Option<gpui::ListState>,
    /// The width the rows not drawn yet were last estimated for.
    estimated: Rc<std::cell::Cell<f32>>,
    measurement: std::cell::Cell<(u32, u32, Option<usize>)>,
}
impl Viewport {
    fn new(grouping: &Grouping, selected: Option<usize>) -> Self {
        let entries = grouping.entries(selected);
        let mut row_order = Vec::new();
        let mut row_positions = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            if let Entry::Result(source) = *entry {
                row_positions.insert(source, (index, row_order.len()));
                row_order.push(source);
            }
        }
        let list = (row_order.len() > VIRTUAL_THRESHOLD)
            .then(|| gpui::ListState::new(entries.len(), gpui::ListAlignment::Top, px(120.)));
        Self {
            selected,
            entries,
            row_order,
            row_positions,
            list,
            estimated: Default::default(),
            measurement: Default::default(),
        }
    }

    fn measure(&self, width: f32, height: f32, menu: Option<usize>) {
        let old = self
            .measurement
            .replace((width.to_bits(), height.to_bits(), menu));
        let Some(list) = &self.list else { return };
        if old.0 != width.to_bits() || old.1 != height.to_bits() {
            list.remeasure();
            self.estimated.set(0.);
        } else if old.2 != menu {
            for source in [old.2, menu].into_iter().flatten() {
                if let Some((index, _)) = self.row_positions.get(&source) {
                    list.remeasure_items(*index..*index + 1);
                }
            }
        }
    }
}

#[derive(Default)]
struct ResultsCache {
    grouping: Option<Rc<Grouping>>,
    viewport: Option<Rc<Viewport>>,
    /// The row at the top of the replaced list and how far it was scrolled past.
    anchor: Option<(usize, gpui::Pixels)>,
}

#[derive(Default)]
pub(super) struct Results(RefCell<ResultsCache>);
impl Results {
    pub(super) fn invalidate(&self) {
        *self.0.borrow_mut() = Default::default();
    }
    /// The first row on screen and the scroll offset inside it, when the list left its top.
    pub(super) fn top_row(&self) -> Option<(usize, gpui::Pixels)> {
        let cache = self.0.borrow();
        // Replaced again before it was drawn: the row it was about to keep at the top.
        let Some(viewport) = cache.viewport.as_ref() else {
            return cache.anchor;
        };
        let top = viewport.list.as_ref()?.logical_scroll_top();
        if top.item_ix == 0 && top.offset_in_item <= px(0.) {
            return None;
        }
        viewport.entries[top.item_ix.min(viewport.entries.len())..]
            .iter()
            .enumerate()
            .find_map(|(after, entry)| match entry {
                Entry::Result(row) => Some((*row, if after == 0 { top.offset_in_item } else { px(0.) })),
                _ => None,
            })
    }
    /// The rows changed; `anchor` is the new place of the row that was at the top.
    pub(super) fn replace(&self, anchor: Option<(usize, gpui::Pixels)>) {
        *self.0.borrow_mut() = ResultsCache {
            anchor,
            ..Default::default()
        };
    }
    fn viewport(
        &self,
        rows: &[Arc<StreamItem>],
        described: &[Group],
        filter: Option<&str>,
    ) -> (Rc<Grouping>, Rc<Viewport>) {
        let mut cache = self.0.borrow_mut();
        let groups = cache
            .grouping
            .get_or_insert_with(|| Rc::new(Grouping::new(rows, described)))
            .clone();
        let anchor = cache.anchor.take();
        let selected = groups.selected(filter);
        let viewport = cache
            .viewport
            .get_or_insert_with(|| Rc::new(Viewport::new(&groups, selected)));
        if viewport.selected != selected {
            *viewport = Rc::new(Viewport::new(&groups, selected));
        }
        if let Some((row, offset_in_item)) = anchor
            && let Some((list, (index, _))) = viewport.list.as_ref().zip(viewport.row_positions.get(&row))
        {
            list.scroll_to(gpui::ListOffset {
                item_ix: *index,
                offset_in_item,
            });
        }
        (groups, viewport.clone())
    }
    fn is_current(&self, viewport: &Rc<Viewport>) -> bool {
        self.0
            .borrow()
            .viewport
            .as_ref()
            .is_some_and(|active| Rc::ptr_eq(active, viewport))
    }
}

pub(super) fn navigate_virtual(a: &Desktop, key: &str, window: &Window) -> bool {
    if !matches!(a.page, Page::Streams { .. })
        || a.stream_menu.is_some()
        || !matches!(key, "up" | "down" | "pageup" | "pagedown" | "home" | "end")
    {
        return false;
    }
    let Some(source) = a
        .spatial
        .selected(window)
        .and_then(|id| id.strip_prefix("stream:")?.parse::<usize>().ok())
    else {
        return false;
    };
    let viewport = a.stream_results.0.borrow().viewport.clone();
    let Some(viewport) = viewport else { return false };
    let Some(list) = viewport.list.as_ref() else {
        return false;
    };
    let Some((_, ordinal)) = viewport.row_positions.get(&source).copied() else {
        return false;
    };
    let last = viewport.row_order.len() - 1;
    let page = ((f32::from(list.viewport_bounds().size.height) / 73.).floor() as usize).max(1);
    let next = match key {
        "up" => match ordinal.checked_sub(1) {
            Some(previous) => previous,
            None => return false,
        },
        "down" => ordinal.saturating_add(1).min(last),
        "pageup" => ordinal.saturating_sub(page),
        "pagedown" => ordinal.saturating_add(page).min(last),
        "home" => 0,
        "end" => last,
        _ => return false,
    };
    let target = viewport.row_order[next];
    if target != source {
        let (index, _) = viewport.row_positions[&target];
        if matches!(key, "home" | "end") || list.bounds_for_item(index).is_none() {
            list.scroll_to(gpui::ListOffset {
                item_ix: index,
                offset_in_item: px(0.),
            });
        } else {
            list.scroll_to_reveal_item(index);
        }
        // Paint establishes the real GPUI focus handle, including after a jump to an
        // item that has never been materialized.
        a.spatial.reveal_focus(format!("stream:{target}"));
    }
    true
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
thread_local! {
    pub(super) static TEST_DOWNLOAD_ITEM: std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>
        = const { std::cell::Cell::new(None) };
}

pub(super) fn screen(
    m: &Arc<MetaDetails>,
    vid: &str,
    streams: &[Arc<StreamItem>],
    a: &Desktop,
    width: f32,
    height: f32,
    cx: &Context<Player>,
) -> Div {
    let appearance = a.native_settings.stream_appearance.unwrap_or_default();
    // One that is numbered only in part is shown as the title it belongs to.
    let ep = m
        .videos
        .iter()
        .find(|e| e.id == vid && e.season.is_some() && e.episode.is_some());
    let is_episode = m.kind != "movie" && ep.is_some();
    let (narrow, left, hero_height) = match status::layout(width, height, is_episode) {
        status::Layout::Compact { hero_height } => (true, 0., hero_height),
        status::Layout::Wide { pane_left } => (false, pane_left, 0.),
    };
    if let Some(message) = opening_message(a, cx) {
        return opening_scene(m, a, (width, height), Some(message), None, true, cx);
    }
    let mut scene = div()
        .relative()
        .w_full()
        .h(px(height))
        .overflow_hidden()
        .child(backdrop::view(m, a, (width, height)));
    if !narrow {
        let side = backdrop::title_width(width, height, left);
        let mut identity = col()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(side))
            .p(px(24.))
            .items_center()
            .justify_center()
            .text_center();
        if let Some((cache, url)) = a
            .data
            .as_ref()
            .and_then(|d| d.images.as_ref())
            .zip(a.artwork.logo_url(m.logo.as_ref(), 560))
        {
            identity = identity.child(
                a.artwork
                    .middle_logo(cache.clone(), url.clone(), 560)
                    .w(px((side - 48.) * 0.8))
                    .h(px(120.)),
            )
        } else {
            let (size, line, lines) = if is_episode { (28., 52., 2) } else { (32., 42., 3) };
            let name = || {
                text::text(size, line)
                    .max_w(px((side - 48.) * 0.8))
                    .font_weight(FontWeight::BLACK)
                    .line_clamp(lines)
                    .child(m.name.clone())
            };
            identity = identity.child(text::shadowed(if is_episode { 0. } else { 2. }, name))
        }
        if let Some(e) = ep
            && m.kind != "movie"
        {
            let caption = match (e.season, e.episode) {
                (Some(s), Some(n)) => crate::locale_format::text(
                    cx,
                    "streams_episode_title_with_name",
                    "S%1$d E%2$d   %3$s",
                    &[
                        crate::locale_format::Arg::Number(s),
                        crate::locale_format::Arg::Number(n),
                        crate::locale_format::Arg::Text(&e.title),
                    ],
                ),
                _ => e.title.clone(),
            };
            let line = || {
                text::text(16., 24.)
                    .max_w(px((side - 48.) * 0.8))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text::muted(0.95))
                    .truncate()
                    .child(caption.clone())
            };
            identity = identity.child(text::shadowed(0., line).mt(px(12.)))
        }
        scene = scene.child(identity)
    } else {
        let header = col().absolute().top_0().left_0().w_full().h(px(hero_height));
        let header = if let Some(e) = ep.filter(|_| is_episode) {
            let caption = match (e.season, e.episode) {
                (Some(s), Some(n)) => crate::locale_format::text(
                    cx,
                    "streams_episode_badge",
                    "S%1$d E%2$d",
                    &[
                        crate::locale_format::Arg::Number(s),
                        crate::locale_format::Arg::Number(n),
                    ],
                ),
                _ => String::new(),
            };
            header
                .justify_end()
                .px(px(16.))
                .pb(px(12.))
                .gap(px(2.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).child(caption))
                .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).line_clamp(2).child(e.title.clone()))
                .child(muted(m.name.clone()).text_size(px(13.)).line_clamp(1))
        } else {
            let movie = header.items_center().justify_center().text_center();
            if let Some((cache, url)) = a
                .data
                .as_ref()
                .and_then(|d| d.images.as_ref())
                .zip(a.artwork.logo_url(m.logo.as_ref(), 560))
            {
                movie.child(
                    a.artwork
                        .middle_logo(cache.clone(), url.clone(), 560)
                        .w(px(width * 0.85))
                        .h(px(80.)),
                )
            } else {
                movie.child(
                    div().px(px(20.)).font_weight(FontWeight::EXTRA_BOLD)
                        .text_size(px(28.)).line_clamp(2).child(m.name.clone()),
                )
            }
        };
        scene = scene.child(header);
    }
    let mut pane = col()
        .absolute()
        .left(px(left))
        .right(px(if narrow { 0. } else { 12. }))
        .top(px(if narrow { hero_height } else { 60. }))
        .bottom(px(if narrow { 0. } else { 12. }))
        .p(px(if narrow { 0. } else { 16. }))
        .gap_0()
        .overflow_hidden()
        .when(!narrow, |node| {
            let edges = [left, 60., width - 12., height - 12.];
            node.child(backdrop::glass(m, a, (width, height), edges))
        });
    let (groups, viewport) = a
        .stream_results
        .viewport(streams, &a.stream_groups, a.stream_filter.as_deref());
    let searching = groups.loading(None);
    viewport.measure(width, height, None);
    let mut chips = row()
        .id("stream-providers")
        .px(px(12.))
        .h(px(52.))
        .gap(px(8.))
        .overflow_x_scroll()
        .restrict_scroll_to_axis()
        .steer(gpui::Axis::Horizontal, cx)
        .flex_none();
    let focus = shell::colors(a).focus_ring.to_rgb_u32();
    let refresh_stamp = route_stamp(a, m, vid);
    let refresh_key = refresh_stamp.clone();
    let refresh = div()
        .id("refresh-streams")
        .role(Role::Button)
        .aria_label(crate::locale::tr(cx, "streams_refresh", "Refresh streams"))
        .cursor_pointer()
        .flex_none()
        .w(px(48.))
        .h(px(36.))
        .rounded(px(16.))
        .bg(text::card(a, 0.6))
        .flex()
        .items_center()
        .justify_center()
        .child(refresh_icon(searching && !cx.reduce_motion()))
        .on_click(cx.listener(move |v, _, _, cx| {
            if let Some(stamp) = &refresh_stamp {
                v.refresh_visible_streams(stamp, cx);
            }
        }));
    let refresh = if refresh_key.is_some() {
        let name = "streams:refresh";
        let ring = a.spatial.ring(name.into(), 16., focus);
        super::spatial::bare_target(refresh, name.into(), a, cx, move |v, cx| {
            if let Some(stamp) = &refresh_key {
                v.refresh_visible_streams(stamp, cx);
            }
        })
        .child(ring)
    } else {
        refresh
    };
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let refresh = {
        let caption = crate::locale::tr(cx, "streams_refresh", "Refresh streams");
        refresh.relative().child(
            gpui::canvas(
                |_, _, _| (),
                move |bounds, _, _, _| super::localized_stream_details_fixture::record(caption, bounds),
            )
            .absolute()
            .inset_0(),
        )
    };
    chips = chips.child(refresh);
    let filter_stamp = action_stamp(a, m, vid);
    for section in std::iter::once(None).chain(
        groups
            .sections
            .iter()
            .enumerate()
            .filter(|(_, section)| section.listed())
            .map(Some),
    ) {
        let i = section.map_or(0, |(index, _)| index + 1);
        let label = section.map_or_else(
            || crate::locale::tr(cx, "collections_tab_all", "All").to_owned(),
            |(_, section)| section.name.clone(),
        );
        let key = section.map(|(_, section)| section.id.clone());
        let stamp = filter_stamp.clone();
        let selected = viewport.selected == section.map(|(index, _)| index);
        #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
        let caption = label.clone();
        let choose = move |v: &mut Player, cx: &mut Context<Player>| {
            let Some(stamp) = &stamp else { return };
            let a = v.app();
            if !route_matches(a, stamp) {
                return;
            }
            let Page::Streams { rows, .. } = &a.page else {
                return;
            };
            let (groups, _) = a
                .stream_results
                .viewport(rows, &a.stream_groups, a.stream_filter.as_deref());
            let listed = groups.sections.iter().filter(|section| section.listed());
            if !status::filter_present(
                key.as_deref(),
                listed.map(|section| section.id.as_str()),
                a.loading,
            ) {
                return;
            }
            a.stream_filter = key.clone();
            a.stream_menu = None;
            cx.notify()
        };
        chips = chips.child(filter_chip(i, label, selected, a, cx, choose).when(true, |node| {
            #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
            let node = node.relative().child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, _, _| super::localized_stream_details_fixture::record(&caption, bounds),
                )
                .absolute()
                .inset_0(),
            );
            node
        }))
    }
    let resume = a.stream_page.resume.as_ref().and_then(|resume| resume.text(cx));
    pane = pane
        .children(resume.map(|words| {
            div()
                .flex_none()
                .self_start()
                .mb(px(8.))
                .when(narrow, |banner| banner.mt(px(8.)).ml(px(12.)))
                .px(px(14.))
                .py(px(10.))
                .rounded(px(18.))
                .bg(text::bright(0.08))
                .child(
                    text::text(14., 20.)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(words),
                )
        }))
        .child(chips)
        .children(active_scrapers(&groups, a, cx))
        .children(shared_stream(m, vid, a, cx));
    let shared = super::party::shared(a, m, vid, cx).is_some();
    let tone = super::scrollbar::Tone::themed(a);
    if let Some(list_state) = viewport.list.as_ref() {
        let weak = cx.weak_entity();
        let results = viewport.clone();
        let virtual_list = gpui::list(list_state.clone(), move |index, _, app| {
            let Some(entry) = results.entries.get(index).copied() else {
                return div().into_any_element();
            };
            weak.update(app, |v, cx| {
                let Some(a) = v
                    .desktop
                    .as_ref()
                    .filter(|a| a.stream_results.is_current(&results))
                else {
                    return div().into_any_element();
                };
                let Page::Streams { meta, video, rows } = &a.page else {
                    return div().into_any_element();
                };
                let gap = if matches!(entry, Entry::Result(_)) {
                    10.
                } else {
                    0.
                };
                let mut item = col().w_full().pb(px(gap));
                match entry {
                    Entry::Heading(group) => item = item.child(heading(group, &groups, a, cx)),
                    Entry::Source(group, source) => {
                        item = item.child(source_heading(&groups.sections[group].sources[source].0));
                    }
                    Entry::Checking => item = item.child(checking_more(a, cx)),
                    Entry::Result(i) => {
                        let Some(stream) = rows.get(i) else {
                            return div().into_any_element();
                        };
                        item = item.child(result_row(i, stream, meta, video, a, appearance, cx));
                    }
                }
                item.into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full()
        .px(px(12.))
        .pt(px(12.))
        .pb(px(BELOW));
        let rows = super::scrollbar::Target::Rows {
            list: list_state.clone(),
            estimated: viewport.estimated.clone(),
        };
        let mover = a.page_mover.area_of_rows(rows.clone());
        let bar = super::scrollbar::vertical("streams-scrollbar", rows, tone);
        return scene.child(pane.child(framed(virtual_list, bar, mover)));
    }
    let scroll = a.panes.handle("streams");
    let mut list = col()
        .id("stream-list")
        .gap_0()
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .restrict_scroll_to_axis()
        .px(px(12.))
        .pt(px(12.))
        .pb(px(BELOW));
    if viewport.row_order.is_empty() {
        let since = &a.home.skeleton_since;
        let since = since
            .replace(None)
            .unwrap_or_else(|| cx.background_executor().now());
        a.home.skeleton_since.set(Some(since));
        // The placeholder cards stand for every provider on screen until the first result.
        let state = if groups.loading(viewport.selected) {
            status::FetchState::Loading
        } else {
            a.stream_fetch.visible(0)
        };
        let shown = !shared || state == status::FetchState::Loading;
        list = list.children(
            shown
                .then(|| {
                    let accent = text::accent(a).0;
                    let light = || super::hero_placeholder::skeleton(4., since, true).into_any_element();
                    let sweep =
                        |words: SharedString| shimmer::text("streams-finding", words.to_string(), accent, cx);
                    status::block(
                        state,
                        status::Palette {
                            accent,
                            muted: text::muted(1.),
                        },
                        status::Parts {
                            text: &text::text,
                            light: &light,
                            sweep: &sweep,
                        },
                        |key, fallback| crate::locale::tr(cx, key, fallback).to_owned().into(),
                    )
                })
                .flatten(),
        );
    }
    for entry in &viewport.entries {
        match *entry {
            Entry::Heading(_) if viewport.row_order.is_empty() => {}
            Entry::Heading(group) => list = list.child(heading(group, &groups, a, cx)),
            Entry::Source(group, source) => {
                list = list.child(source_heading(&groups.sections[group].sources[source].0));
            }
            Entry::Checking => list = list.child(checking_more(a, cx)),
            Entry::Result(i) => {
                list = list.child(result_row(i, &streams[i], m, vid, a, appearance, cx).mb(px(10.)));
            }
        }
    }
    let bar = super::scrollbar::vertical("streams-scrollbar", &scroll, tone);
    let mover = a.page_mover.area(&scroll, gpui::Axis::Vertical, |_, _| {});
    scene.child(pane.child(framed(list, bar, mover)))
}

/// The stream the host of the party shares, over the others.
fn shared_stream(meta: &Arc<MetaDetails>, video: &str, a: &Desktop, cx: &Context<Player>) -> Option<Div> {
    let (stream, label) = super::party::shared(a, meta, video, cx)?;
    let playable = a.data.as_ref().is_some_and(|data| data.can_play(&stream));
    let name = stream.name.clone().unwrap_or_default();
    let line = text::accent(a).0.opacity(0.52);
    let about = stream.description.clone().filter(|text| !text.trim().is_empty());
    let addon = stream.addon_name.clone();
    let (meta, video) = (meta.clone(), video.to_owned());
    let ring = shell::colors(a).focus_ring.to_rgb_u32();
    let play = move |v: &mut Player, cx: &mut Context<Player>| {
        v.app().stream_page.replaced = false;
        v.app().stream_page.goes_on = false;
        v.play_row(meta.clone(), video.clone(), stream.clone(), cx);
    };
    let clicked = play.clone();
    let card = row()
        .id("shared-stream")
        .role(Role::Button)
        .aria_label(name.clone())
        .w_full()
        .min_h(px(68.))
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(12.))
        .border_1()
        .border_color(line)
        .bg(rgba(0xffffff0d))
        .child(
            col()
                .gap_0()
                .flex_1()
                .min_w_0()
                .child(stream_name(name))
                .children(about.map(stream_text)),
        )
        .child(
            div()
                .text_color(rgb(0xbdbbc4))
                .flex_none()
                .text_size(px(12.))
                .line_height(px(16.))
                .child(stream_label(addon)),
        )
        .when(playable, |card| {
            card.cursor_pointer()
                .hover(|card| card.bg(rgba(0xffffff20)))
                .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)))
        });
    let card = if playable {
        let frame = a.spatial.ring("shared-stream".into(), 12., ring);
        super::spatial::bare_target(card, "shared-stream".into(), a, cx, play).child(frame)
    } else {
        card.opacity(0.6)
    };
    let title = div().px(px(12.)).py(px(8.)).child(section_title(label));
    Some(
        col()
            .flex_none()
            .gap_0()
            .px(px(12.))
            .pt(px(12.))
            .child(title)
            .child(card),
    )
}

/// The room below the last result: the list's own padding, and what `nuvioSafeBottomPadding` adds.
const BELOW: f32 = 92.;

/// `FilterChip`: all results, or those of one provider.
fn filter_chip(
    n: usize,
    label: String,
    selected: bool,
    a: &Desktop,
    cx: &Context<Player>,
    choose: impl Fn(&mut Player, &mut Context<Player>) + Clone + 'static,
) -> gpui::Stateful<Div> {
    let (ground, ink) = if selected {
        text::accent(a)
    } else {
        (text::card(a, 0.6), text::bright(1.))
    };
    let weight = if selected {
        FontWeight::BOLD
    } else {
        FontWeight::SEMIBOLD
    };
    let clicked = choose.clone();
    let chip = div()
        .id(("stream-tab", n))
        .role(Role::Button)
        .aria_label(label.clone())
        .aria_selected(selected)
        .cursor_pointer()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .h(px(36.))
        .px(px(14.))
        .rounded(px(16.))
        .bg(ground)
        .child(
            text::text(14., 20.)
                .font_weight(weight)
                .text_color(ink)
                .whitespace_nowrap()
                .child(label),
        )
        .on_click(cx.listener(move |v, _, _, cx| clicked(v, cx)));
    let name = format!("stream-tab:{n}");
    let ring = a
        .spatial
        .ring(name.clone(), 16., shell::colors(a).focus_ring.to_rgb_u32());
    super::spatial::bare_target(chip, name, a, cx, choose).child(ring)
}

/// The list with its scrollbar over its right edge.
fn framed(
    list: impl IntoElement,
    bar: super::scrollbar::Scrollbar,
    mover: gpui::Canvas<gpui::Hitbox>,
) -> Div {
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(mover)
        .child(list)
        .child(bar)
}

fn refresh_icon(spinning: bool) -> gpui::AnyElement {
    let icon = gpui::svg()
        .path("material:refresh")
        .size(px(20.))
        .text_color(text::bright(1.));
    if !spinning {
        return icon.into_any_element();
    }
    icon.with_animation(
        "streams-refreshing",
        gpui::Animation::new(Duration::from_secs(1)).repeat(),
        |icon, turn| icon.with_transformation(gpui::Transformation::rotate(gpui::percentage(turn))),
    )
    .into_any_element()
}

/// `ActiveScrapersStatusBlock`: the providers still being asked.
fn active_scrapers(groups: &Grouping, a: &Desktop, cx: &gpui::App) -> Option<Div> {
    let mut names: Vec<&str> = Vec::new();
    for section in groups.sections.iter().filter(|section| section.loading) {
        if !section.name.is_empty() && !names.contains(&section.name.as_str()) {
            names.push(&section.name);
        }
    }
    if names.is_empty() {
        return None;
    }
    Some(
        col()
            .flex_none()
            .gap(px(6.))
            .mb(px(4.))
            .px(px(16.))
            .py(px(8.))
            .child(
                text::text(12., 16.)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(text::muted(0.8))
                    .child(crate::locale::tr(
                        cx,
                        "streams_active_scrapers",
                        "Active scrapers",
                    )),
            )
            .child(
                row()
                    .id("active-scrapers")
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .steer(gpui::Axis::Horizontal, cx)
                    .children(names.into_iter().enumerate().map(|(index, name)| {
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded(px(6.))
                            .bg(text::card(a, 0.45))
                            .child(text::text(11., 16.).child(shimmer::text(
                                ("active-scraper", index),
                                name.to_owned(),
                                text::muted(1.),
                                cx,
                            )))
                    })),
            ),
    )
}

/// `StreamSectionHeader`.
fn section_title(name: String) -> Div {
    text::text(14., 20.)
        .font_weight(FontWeight::BOLD)
        .text_color(text::bright(0.9))
        .child(name)
}
/// The name of a stream, with the lines its provider gave it.
fn stream_name(name: String) -> Div {
    text::text(14., 20.)
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(0xffffff))
        .opacity(0.92)
        .child(stream_label(name))
}
/// What the provider says about it, all of it.
fn stream_text(words: String) -> Div {
    text::text(12., 18.)
        .material_lines(12. * 1.08, 18. * 1.08)
        .down(2.)
        .text_color(rgb(0xffffff))
        .opacity(0.64)
        .child(stream_label(words))
}

fn heading(group: usize, groups: &Grouping, a: &Desktop, cx: &gpui::App) -> gpui::Stateful<Div> {
    let section = &groups.sections[group];
    div()
        .id(("result-heading", group))
        .flex()
        .items_center()
        .justify_between()
        .py(px(8.))
        .px(px(12.))
        .child(section_title(section.name.clone()))
        .children(section.loading.then(|| {
            let id = ("result-fetching", group);
            fetching_label(id, "streams_fetching", "Fetching…", a, cx)
        }))
}

/// `labelLarge` below the provider name, only when a provider mixes several sources.
fn source_heading(name: &str) -> Div {
    div().px(px(12.)).py(px(6.)).child(
        text::text(12., 18.)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(text::muted(1.))
            .child(name.to_owned()),
    )
}

fn checking_more(a: &Desktop, cx: &gpui::App) -> Div {
    div()
        .flex()
        .w_full()
        .justify_center()
        .p(px(16.))
        .child(fetching_label(
            "streams-checking",
            "streams_checking_more_addons",
            "Checking more addons…",
            a,
            cx,
        ))
}

fn fetching_label(
    id: impl Into<gpui::ElementId>,
    key: &'static str,
    fallback: &'static str,
    a: &Desktop,
    cx: &gpui::App,
) -> Div {
    let words = crate::locale::tr(cx, key, fallback).to_owned();
    let words = shimmer::text(id, words, text::accent(a).0, cx);
    text::text(12., 16.).font_weight(FontWeight::MEDIUM).child(words)
}

/// The same result after its provider answered again. Built-in Usenet gives its rows a new
/// private name on every update.
pub(super) fn same_result(left: &StreamItem, right: &StreamItem) -> bool {
    left.addon_id == right.addon_id
        && left.name == right.name
        && left.title == right.title
        && left.description == right.description
        && left.url == right.url
        && left.info_hash == right.info_hash
        && left.file_idx == right.file_idx
}

/// Who opens a release ahead.
pub(super) const AHEAD: &str = "streams";
/// The built-in search has answered, so its first release is known.
fn usenet_answered(state: &State) -> bool {
    let usenet = |group: &&Group| group.id == BUILT_IN_USENET_GROUP_ID;
    let usenet = state.groups.iter().find(usenet);
    usenet.is_some_and(|group| !group.loading && !group.streams.is_empty())
}
async fn open_ahead(data: Data, meta: Arc<MetaDetails>, video: String) {
    let episode = meta.videos.iter().find(|episode| episode.id == video);
    let numbers = (episode.and_then(|e| e.season), episode.and_then(|e| e.episode));
    data.open_usenet_ahead(AHEAD, &meta.id, &video, numbers).await;
}

impl Player {
    /// A release played or failed: the lists on screen say so, and put it where it belongs.
    pub(super) fn show_outcomes(&mut self, cx: &mut Context<Self>) {
        self.arrange_drawer(cx);
        let window = self.main_window;
        cx.spawn(async move |this, cx| {
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |v, cx| {
                    let Some(a) = v.desktop.as_mut() else { return };
                    if matches!(a.page, Page::Streams { .. }) && !a.stream_groups.is_empty() {
                        let Some(data) = &a.data else { return };
                        let state = data.with_outcomes(&State::of(a.stream_groups.clone()));
                        a.show_streams(&state, window);
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }
}

impl Desktop {
    /// Shows what a search has found so far. The menu, the keyboard selection and the first
    /// visible row stay on the same results while other providers add theirs around them.
    pub(super) fn show_streams(&mut self, state: &State, window: &Window) {
        let found = state.rows();
        let Page::Streams { rows, .. } = &mut self.page else {
            return;
        };
        let moved = |index: usize| {
            let row = rows.get(index)?;
            if found.get(index).is_some_and(|same| same_result(same, row)) {
                return Some(index);
            }
            found.iter().position(|other| same_result(other, row))
        };
        let menu = self.stream_menu.and_then(moved);
        let anchor = self
            .stream_results
            .top_row()
            .and_then(|(row, offset)| Some((moved(row)?, offset)));
        let selected = self
            .spatial
            .destination(window)
            .and_then(|id| id.strip_prefix("stream:")?.parse::<usize>().ok());
        if let Some(row) = selected
            && let Some(place) = moved(row).filter(|place| *place != row)
        {
            self.spatial.reveal_focus(format!("stream:{place}"));
        }
        *rows = found;
        self.stream_menu = menu;
        // The stored progress's addon becomes the filter once its results show up, once per screen.
        if self.stream_page.provider.as_deref().is_some_and(|provider| {
            state
                .groups
                .iter()
                .any(|group| group.id == provider && !group.streams.is_empty())
        }) {
            self.stream_filter = self.stream_page.provider.take();
        }
        self.stream_groups.clone_from(&state.groups);
        self.stream_results.replace(anchor);
        if self.stream_filter.as_deref().is_some_and(|filter| {
            !state
                .groups
                .iter()
                .any(|group| group.id == filter && (group.loading || !group.streams.is_empty()))
        }) {
            self.stream_filter = None;
        }
        let shown = state.groups.iter().map(|group| group.streams.len()).sum();
        let (failed, attempted) = state.failures();
        self.stream_fetch = if shown == 0 && !state.complete {
            status::FetchState::Loading
        } else {
            status::FetchState::completed(shown, attempted, failed)
        };
    }
}

fn result_row(
    i: usize,
    stream: &Arc<StreamItem>,
    m: &Arc<MetaDetails>,
    vid: &str,
    a: &Desktop,
    appearance: StreamAppearance,
    cx: &Context<Player>,
) -> Div {
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    fixture::materialized(i);
    let label = stream
        .name
        .as_deref()
        .filter(|x| !x.is_empty())
        .or(stream.title.as_deref())
        .unwrap_or(crate::locale::tr(cx, "stream_default_name", "Stream"))
        .to_owned();
    let subtitle = stream
        .description
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let binding = BoundRow::new(a, m, vid, i, stream);
    let pointer_stamp = binding.clone();
    let keyboard_stamp = binding.clone();
    let tags = badges::row(stream, appearance, a, cx);
    let (above, below) = match appearance.placement {
        StreamBadgePlacement::Top => (tags, None),
        StreamBadgePlacement::Bottom => (None, tags),
    };
    let desc = col()
        .gap_0()
        .flex_1()
        .min_w_0()
        .children(above.map(|tags| tags.mb(px(6.))))
        .child(stream_name(label.clone()))
        .children(subtitle.map(|words| stream_text(words.to_owned())))
        .children(below.map(|tags| tags.mt(px(5.))));
    let addon = appearance.logos.then(|| {
        let logo = a
            .data
            .as_ref()
            .and_then(|d| d.images.as_ref())
            .zip(stream.addon_logo.as_ref().filter(|url| !url.trim().is_empty()))
            .map(|(cache, url)| {
                a.artwork
                    .fitted(cache.clone(), url.clone(), 48, 6., ObjectFit::Contain)
                    .size(px(28.))
                    .flex_none()
            });
        col()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .max_w(px(96.))
            .ml(px(12.))
            .children(logo)
            .child(
                text::text(10., 14.)
                    .text_color(text::muted(1.))
                    .max_w_full()
                    .truncate()
                    .child(stream_label(stream.addon_name.clone())),
            )
    });
    let main = div()
        .id(("stream", i))
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h(px(68.))
        .items_center()
        .p(px(14.))
        .child(desc)
        .children(addon)
        .on_click(cx.listener(move |v, _, _, cx| {
            if let Some(stamp) = &pointer_stamp {
                v.play_visible_stream(stamp, cx);
            }
        }));
    let ring = shell::colors(a).focus_ring.to_rgb_u32();
    let ring = a.spatial.ring(format!("stream:{i}"), 12., ring);
    let main = super::spatial::bare_target(main, format!("stream:{i}"), a, cx, move |v, cx| {
        if let Some(stamp) = &keyboard_stamp {
            v.play_visible_stream(stamp, cx);
        }
    });
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    let main = if crate::services::media_servers::Access::recognizes(stream) {
        main.relative()
            .child(super::media_servers::tests::saved_provider_fixture::mark((
                "source", i,
            )))
    } else {
        main
    };
    let pointer_binding = binding.clone();
    row()
        .relative()
        .gap_0()
        .w_full()
        .rounded(px(12.))
        .bg(rgba(0xffffff0d))
        .hover(|card| card.bg(rgba(0xffffff20)))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |v, e: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if let Some(binding) = &pointer_binding {
                    v.open_stream_menu(binding, e.position, window, cx);
                }
            }),
        )
        .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, window, cx| {
            // The keyboard's way to a context menu.
            let stroke = &e.keystroke;
            if !(stroke.key == "menu" || stroke.key == "f10" && stroke.modifiers.shift) {
                return;
            }
            cx.stop_propagation();
            if let Some(binding) = &binding {
                let size = crate::title_bar::room(window);
                v.open_stream_menu(
                    binding,
                    gpui::point(size.width / 2., size.height / 2.),
                    window,
                    cx,
                );
            }
        }))
        .child(main)
        .child(ring)
}

#[cfg(test)]
#[test]
fn stream_grouping_follows_the_search_and_falls_back_to_addon_names() {
    use Entry::{Checking, Heading as H, Result as R, Source as S};
    let row = |source: Option<&str>, addon: &str| StreamItem {
        source_name: source.map(str::to_owned),
        addon_name: addon.into(),
        ..Default::default()
    };
    let group = |id: &str, name: &str, streams: Vec<StreamItem>, loading| Group {
        id: id.into(),
        name: name.into(),
        streams: services::stream_search::shared(streams),
        loading,
        failed: false,
    };
    let scrapers = vec![
        row(Some("beta"), "P"),
        row(Some("Alpha"), "P"),
        row(Some("beta"), "P"),
    ];
    let described = [
        group("addon:a", "Same name", vec![row(None, "Same name")], false),
        group("addon:b", "Same name", vec![row(None, "Same name")], false),
        group("quiet", "Quiet", vec![], false),
        group("plugin", "P", scrapers, false),
        group("slow", "Slow", vec![], true),
    ];
    let rows: Vec<_> = described
        .iter()
        .flat_map(|g| g.streams.iter().cloned())
        .collect();
    let groups = Grouping::new(&rows, &described);
    // Providers that share a name stay apart, one with nothing is not listed, and scraper sources
    // are sorted by name under their provider.
    assert_eq!(
        groups.entries(None),
        [
            H(0),
            R(0),
            H(1),
            R(1),
            H(3),
            S(3, 0),
            R(3),
            S(3, 1),
            R(2),
            R(4),
            H(4),
            Checking
        ]
    );
    assert_eq!(groups.selected(Some("quiet")), None);
    assert_eq!(groups.entries(groups.selected(Some("addon:b"))), [R(1)]);
    assert_eq!(groups.entries(groups.selected(Some("slow"))), []);

    let ready = [row(None, "B"), row(None, "A"), row(None, "B")].map(Arc::new);
    let groups = Grouping::new(&ready, &[]);
    assert_eq!(groups.entries(None), [H(0), R(0), R(2), H(1), R(1)]);
    let cache = Results::default();
    let (_, first) = cache.viewport(&ready, &[], None);
    assert!(first.list.is_none());
    assert!(cache.is_current(&first));
    let (_, filtered) = cache.viewport(&ready, &[], Some("A"));
    assert!(!cache.is_current(&first));
    assert!(cache.is_current(&filtered));
    cache.invalidate();
    assert!(!cache.is_current(&filtered));
    // Two updates before the next frame keep the place of the first.
    cache.replace(Some((2, px(12.))));
    assert_eq!(cache.top_row(), Some((2, px(12.))));
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod fixture {
    use super::*;
    use gpui::{HeadlessAppContext, WindowHandle, size};
    use std::{
        collections::BTreeSet,
        path::PathBuf,
        time::{Duration, Instant},
    };

    thread_local! {
        static LIVE: RefCell<BTreeSet<usize>> = const { RefCell::new(BTreeSet::new()) };
    }
    pub(super) fn materialized(index: usize) {
        LIVE.with_borrow_mut(|seen| {
            seen.insert(index);
        });
    }

    fn selected(app: &mut HeadlessAppContext, win: WindowHandle<Player>) -> Option<String> {
        app.update_window(win.into(), |root, w, cx| {
            root.downcast::<Player>()
                .ok()
                .unwrap()
                .read(cx)
                .desktop
                .as_ref()?
                .spatial
                .selected(w)
        })
        .unwrap()
    }
    fn press(app: &mut HeadlessAppContext, win: WindowHandle<Player>, key: &'static str) {
        app.update_window(win.into(), |_, w, cx| {
            w.draw(cx).clear(cx);
            w.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        })
        .unwrap();
        app.run_until_parked();
    }
    fn wait_selected(app: &mut HeadlessAppContext, win: WindowHandle<Player>, wanted: &str) {
        let start = Instant::now();
        loop {
            app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .unwrap();
            app.run_until_parked();
            if selected(app, win).as_deref() == Some(wanted) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "wanted {wanted}, got {:?}",
                selected(app, win)
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with real fonts"]
    fn real_desktop_stream_labels_keep_colour_in_bold_and_muted_text() {
        struct Labels;
        impl gpui::Render for Labels {
            fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
                col()
                    .size_full()
                    .bg(rgb(0x252529))
                    .p(px(12.))
                    .gap_0()
                    .font_family(crate::assets::ui_font_family())
                    .child(stream_name("[AIO⚡] Example 2160p".into()))
                    .child(stream_text("📦 8.29 GB · ⚡ 23 Mbps · 📅 597d".into()))
            }
        }
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(400.), px(68.)), |_, cx| cx.new(|_| Labels))
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let image = app.capture_screenshot(win.into()).unwrap();
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        image.save(scratch.join("stream-labels.png")).unwrap();
        for rows in [12..32, 32..56] {
            assert!(
                image.enumerate_pixels().any(|(_, y, pixel)| {
                    let [r, g, b, _] = pixel.0;
                    rows.contains(&y) && r > 140 && g > 95 && b < 60
                }),
                "expected a yellow bolt in rows {rows:?}"
            );
        }
    }

    #[test]
    #[ignore = "run tools/verify-desktop.sh with Vulkan/real fonts"]
    fn real_desktop_large_stream_results_materialize_visible_rows_and_reach_tail() {
        let scratch = PathBuf::from(std::env::var_os("NUVIO_APP_SMOKE_DIR").expect("Use verify-desktop.sh"));
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(576.)), |w, cx| {
                cx.new(|cx| {
                    let mut v = Player::new(w, cx);
                    v.desktop = Some(Desktop::new());
                    let meta = Arc::new(MetaDetails {
                        id: "fixture".into(),
                        name: "Large stream fixture".into(),
                        kind: "movie".into(),
                        ..Default::default()
                    });
                    let rows = (0..640)
                        .map(|i| StreamItem {
                            name: Some(format!("Generated source {i:03}")),
                            description: (i % 3 == 0)
                                .then(|| "Second line for variable result height\nThird line".into()),
                            addon_name: format!("Provider {}", i % 8),
                            url: Some(format!("http://127.0.0.1:9/nonexistent/{i}.mp4")),
                            ..Default::default()
                        })
                        .map(Arc::new)
                        .collect();
                    v.app().navigate(
                        Page::Streams {
                            meta,
                            video: "fixture".into(),
                            rows,
                        },
                        false,
                    );
                    v
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.);
        LIVE.with_borrow_mut(BTreeSet::clear);
        app.update_window(win.into(), |root, w, cx| {
            w.activate_window();
            root.downcast::<Player>()
                .ok()
                .unwrap()
                .read(cx)
                .focus
                .clone()
                .focus(w, cx);
            w.draw(cx).clear(cx);
        })
        .unwrap();
        let initial = LIVE.with_borrow(Clone::clone);
        assert!(
            initial.len() >= 3 && initial.len() < 30,
            "materialized {} of 640 rows",
            initial.len()
        );
        assert!(initial.contains(&0));
        assert!(!initial.contains(&639));
        // The back button, the providers, the sources.
        for _ in 0..3 {
            press(&mut app, win, "down");
        }
        wait_selected(&mut app, win, "stream:0");
        LIVE.with_borrow_mut(BTreeSet::clear);
        press(&mut app, win, "end");
        wait_selected(&mut app, win, "stream:639");
        let tail = LIVE.with_borrow(Clone::clone);
        assert!(
            tail.contains(&639) && tail.len() < 40,
            "tail materialization visited {} rows",
            tail.len()
        );
        press(&mut app, win, "up");
        wait_selected(&mut app, win, "stream:631");
        app.capture_screenshot(win.into())
            .unwrap()
            .save(scratch.join("streams-virtual-tail.png"))
            .unwrap();
        eprintln!(
            "Streams: materialized {} initially and {} during End jump of 640 synthetic rows",
            initial.len(),
            tail.len()
        );
    }
}
