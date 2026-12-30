//! Settings → Tracking (`TrackingSettingsPage.kt`, `TrackingProviderCards.kt`): signing in to Trakt,
//! Simkl and MDBList, and where the library, the progress and the ratings come from.
use super::*;
use crate::desktop::dialog;
use crate::locale_format::{Arg, text as pattern};
use gpui::{AnyElement, ElementId, ObjectFit, StyledImage, img, rgba};
use nuvio_gpui_tracking::{
    MdbListLibraryListOption,
    mdblist::{self, MdbListAuthUiState, MdbListConnectionMode},
    simkl::{self, SimklCardState},
    simkl_tracking,
    tracking::{self as sources, TrackingSettingsUiState},
    trakt, trakt_sync,
};
use nuvio_trackers::{
    simkl::auth::{SimklAuthError, SimklConnectionMode},
    tracking::{
        LibrarySourceMode as LibrarySource, MoreLikeThisSource as RelatedSource,
        SimklAnimeIdPreference as AnimeId, SimklRewatchMode as Rewatch, TrackingProviderId as Service,
        TrackingSettingsPatch as Patch, WatchProgressSource as ProgressSource,
    },
    trakt::{TraktAuthUiState, TraktConnectionMode},
};

const DAYS: [i32; 7] = [14, 30, 60, 90, 180, 365, 0];
/// A choice, its name and what it does.
type Choice<T> = (T, &'static str, &'static str);
#[rustfmt::skip]
const PROGRESS: [Choice<ProgressSource>; 4] = [
    (ProgressSource::NuvioSync, "trakt_watch_progress_source_nuvio", "settings_tracking_nuvio_progress_description"),
    (ProgressSource::Trakt, "trakt_watch_progress_source_trakt", "settings_tracking_trakt_progress_description"),
    (ProgressSource::Simkl, "tracking_source_simkl", "settings_tracking_simkl_progress_description"),
    (ProgressSource::MdbList, "tracking_source_mdblist", "settings_mdblist_progress_description"),
];
#[rustfmt::skip]
const LIBRARY: [Choice<LibrarySource>; 4] = [
    (LibrarySource::Local, "trakt_library_source_nuvio", "settings_tracking_nuvio_library_description"),
    (LibrarySource::Trakt, "trakt_library_source_trakt", "settings_tracking_trakt_library_description"),
    (LibrarySource::Simkl, "tracking_source_simkl", "settings_tracking_simkl_library_description"),
    (LibrarySource::MdbList, "tracking_source_mdblist", "settings_mdblist_library_description"),
];
#[rustfmt::skip]
const RELATED: [Choice<RelatedSource>; 3] = [
    (RelatedSource::Trakt, "trakt_more_like_this_source_trakt", "settings_tracking_trakt_recommendations_description"),
    (RelatedSource::Tmdb, "trakt_more_like_this_source_tmdb", "settings_tracking_tmdb_recommendations_description"),
    (RelatedSource::Simkl, "trakt_more_like_this_source_simkl", "settings_tracking_simkl_recommendations_description"),
];

#[rustfmt::skip]
const ANIME_IDS: [Choice<AnimeId>; 4] = [
    (AnimeId::Imdb, "settings_tracking_anime_id_imdb", "settings_tracking_anime_id_imdb_description"),
    (AnimeId::Mal, "settings_tracking_anime_id_mal", "settings_tracking_anime_id_mal_description"),
    (AnimeId::Kitsu, "settings_tracking_anime_id_kitsu", "settings_tracking_anime_id_kitsu_description"),
    (AnimeId::Tvdb, "settings_tracking_anime_id_tvdb", "settings_tracking_anime_id_tvdb_description"),
];
#[rustfmt::skip]
const REWATCHES: [Choice<Rewatch>; 3] = [
    (Rewatch::Off, "settings_tracking_rewatch_off", "settings_tracking_rewatch_off_description"),
    (Rewatch::SemiAutomatic, "settings_tracking_rewatch_semi_automatic", "settings_tracking_rewatch_semi_automatic_description"),
    (Rewatch::Automatic, "settings_tracking_rewatch_automatic", "settings_tracking_rewatch_automatic_description"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    Library,
    Progress,
    Related,
    Window,
    Ratings,
    Lists,
    AnimeIds,
    Rewatches,
    /// The plan of the account does not record rewatches.
    RewatchPlan,
    SimklInfo,
    Disconnect(Service),
}

/// What the services said last.
struct Accounts {
    trakt: TraktAuthUiState,
    simkl: SimklCardState,
    mdblist: MdbListAuthUiState,
    sources: TrackingSettingsUiState,
    lists: (Vec<MdbListLibraryListOption>, bool),
}

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    accounts: Option<Accounts>,
    open: Option<(Open, FocusHandle)>,
    copied: Option<String>,
    /// Whether the switch of a list is being saved, and why the last one was not.
    list_saving: bool,
    list_error: Option<String>,
}
impl Ui {
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(super) fn loaded(&self) -> bool {
        self.accounts.is_some()
    }
}

fn read(data: &Data) -> Accounts {
    let t = data.tracking();
    Accounts {
        trakt: trakt::trakt_auth_state(t.app(), t.api()),
        simkl: simkl::simkl_auth_state(t.app(), t.api()),
        mdblist: mdblist::mdblist_auth_state(t.app(), t.api()),
        sources: sources::tracking_settings_get(t.api()),
        lists: t.mdblist_lists(),
    }
}

/// The page to open, if the answer names one, or why it failed.
type Asked = std::result::Result<Option<String>, String>;

impl Player {
    pub(in crate::desktop) fn load_trackers(&mut self, cx: &mut Context<Self>) {
        self.app().native_settings.trackers = Ui::default();
        self.follow_tracking_source();
        self.read_trackers(cx);
    }

    /// Shows what the services say now, while the page is open.
    pub(in crate::desktop) fn read_trackers(&mut self, cx: &mut Context<Self>) {
        self.read_for_page(
            |page| matches!(page, Page::Setting(open) if open == "Tracking"),
            |data| Ok(read(data)),
            |v, accounts, _| v.app().native_settings.trackers.accounts = Some(accounts),
            cx,
        );
    }

    fn ask_tracker<F>(&mut self, ask: impl FnOnce(Data) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Asked> + Send + 'static,
    {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let asked = rt().spawn(ask(data));
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |v, cx| {
                match answer {
                    Ok(Ok(Some(page))) => cx.open_url(&page),
                    Ok(Err(why)) => {
                        let why = message(&why, cx);
                        v.app().notify(why);
                    }
                    _ => {}
                }
                v.read_trackers(cx);
            });
        })
        .detach();
        self.read_trackers(cx);
    }

    fn change_tracking(&mut self, patch: Patch, cx: &mut Context<Self>) {
        self.app().native_settings.trackers.open = None;
        let change = async move |data: Data| {
            let t = data.tracking();
            let changed = sources::tracking_settings_set(t.app(), t.api(), patch).await;
            changed.map(|_| None)
        };
        self.ask_tracker(change, cx);
    }

    /// Simkl keeps rewatches for some plans only, so the plan is read before they are turned on.
    fn choose_rewatches(&mut self, mode: Rewatch, cx: &mut Context<Self>) {
        let a = self.app();
        a.native_settings.trackers.open = None;
        let Some(data) = a.data.clone() else { return };
        let allowed = rt().spawn(async move {
            let t = data.tracking();
            match mode {
                Rewatch::Off => Ok(true),
                _ => simkl_tracking::simkl_rewatch_mode_selectable(t.app(), t.api(), mode).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(allowed)) = allowed.await else { return };
            let _ = this.update(cx, |v, cx| {
                if !allowed {
                    v.open_tracker_dialog(Open::RewatchPlan, cx);
                    return;
                }
                let patch = Patch {
                    simkl_rewatch_mode: Some(mode),
                    ..Default::default()
                };
                v.change_tracking(patch, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn open_tracker_dialog(&mut self, open: Open, cx: &mut Context<Self>) {
        let focus = cx.focus_handle();
        let (handle, window) = (focus.clone(), self.main_window);
        let ui = &mut self.app().native_settings.trackers;
        ui.open = Some((open, focus));
        ui.list_error = None;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| handle.focus(window, cx));
        });
        if open == Open::Lists {
            let prepare = async move |data: Data| {
                data.tracking().mdblist_prepare();
                Ok(None)
            };
            self.ask_tracker(prepare, cx);
        }
        cx.notify();
    }

    pub(in crate::desktop) fn close_tracker_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.app().native_settings.trackers.open.take().is_none() {
            return false;
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }

    /// Changes are saved one at a time.
    fn show_mdblist_list(&mut self, key: String, shown: bool, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone().filter(|_| !a.native_settings.trackers.list_saving) else {
            return;
        };
        a.native_settings.trackers.list_saving = true;
        a.native_settings.trackers.list_error = None;
        let asked = rt().spawn(async move { data.tracking().mdblist_show_list(&key, shown).await });
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |v, cx| {
                let why = answer.ok().and_then(std::result::Result::err);
                let why = why.map(|why| message(&why, cx));
                let ui = &mut v.app().native_settings.trackers;
                ui.list_saving = false;
                ui.list_error = why;
                v.read_trackers(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn copy_code(&mut self, code: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(code.clone()));
        self.app().native_settings.trackers.copied = Some(code.clone());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |v, cx| {
                let copied = &mut v.app().native_settings.trackers.copied;
                if copied.as_ref() == Some(&code) {
                    *copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

fn say(cx: &gpui::App, key: &str) -> &'static str {
    crate::locale::resource(cx, key, "")
}
fn fill(cx: &gpui::App, key: &str, with: &[&str]) -> String {
    let with: Vec<_> = with.iter().map(|with| Arg::Text(with)).collect();
    pattern(cx, key, say(cx, key), &with)
}
/// The services answer with the name of a text or with a sentence.
pub(in crate::desktop) fn message(raw: &str, cx: &gpui::App) -> String {
    let raw = raw.trim_matches(['\u{2}', '\u{3}']);
    match say(cx, raw) {
        "" => raw.to_owned(),
        text => text.to_owned(),
    }
}

struct Brand {
    id: &'static str,
    name: &'static str,
    colors: [u32; 3],
    mark: &'static str,
    word: (&'static str, f32, f32),
}
const TRAKT: Brand = Brand {
    id: "trakt",
    name: "source_trakt",
    colors: [0x7d279b, 0xd61f56, 0xf22125],
    mark: "tracking/trakt.svg",
    word: ("tracking/trakt-word.svg", 86., 38.),
};
const SIMKL: Brand = Brand {
    id: "simkl",
    name: "tracking_source_simkl",
    colors: [0x050505, 0x292929, 0x111111],
    mark: "tracking/simkl.svg",
    word: ("tracking/simkl-word.svg", 124., 30.),
};
const MDBLIST: Brand = Brand {
    id: "mdblist",
    name: "tracking_source_mdblist",
    colors: [0x173d69, 0x225c97, 0x16385d],
    mark: "tracking/mdblist.svg",
    word: ("tracking/mdblist.svg", 32., 32.),
};

type Run = Box<dyn Fn(&mut Player, &mut Context<Player>)>;
fn asks<F>(ask: impl Fn(Data) -> F + Clone + 'static) -> Run
where
    F: Future<Output = Asked> + Send + 'static,
{
    Box::new(move |v, cx| v.ask_tracker(ask.clone(), cx))
}
fn opens(open: Open) -> Run {
    Box::new(move |v, cx| v.open_tracker_dialog(open, cx))
}

/// `TrackingProviderCard`: the brand's gradient with its large mark behind the content.
fn card(brand: Brand, connected: bool, content: Vec<AnyElement>, cx: &Context<Player>) -> Div {
    let (word, width, height) = brand.word;
    let mark = img(brand.mark)
        .absolute()
        .right(px(12.))
        .bottom(px(12.))
        .size(px(150.))
        .object_fit(ObjectFit::Contain)
        .opacity(0.08);
    let word = img(word)
        .w(px(width))
        .h(px(height))
        .object_fit(ObjectFit::Contain)
        .id(ElementId::Name(format!("{}-logo", brand.id).into()))
        .role(Role::Image)
        .aria_label(say(cx, brand.name));
    div()
        .relative()
        .w_full()
        .min_h(px(174.))
        .rounded(px(20.))
        .overflow_hidden()
        .border_1()
        .border_color(rgba(0xffffff33))
        .child(pieces::three_colors(brand.colors, 19., false))
        .child(mark)
        .child(
            stack(14.)
                .relative()
                .p(px(if connected { 20. } else { 18. }))
                .text_color(rgb(0xffffff))
                .child(word)
                .children(content),
        )
}
fn stack(gap: f32) -> Div {
    div().flex().flex_col().gap(px(gap))
}
fn line(size: f32, height: f32, text: impl Into<SharedString>) -> Div {
    div()
        .lines(size * dialog::SCALE, height * dialog::SCALE)
        .child(text.into())
}
fn strong(title: impl Into<SharedString>) -> Div {
    line(15., 22., title).font_weight(FontWeight::SEMIBOLD)
}
fn about(text: &'static str) -> Div {
    line(14., 20., text).text_color(rgba(0xffffffd1))
}
fn identity(title: String, text: &'static str) -> Div {
    stack(4.)
        .child(strong(title))
        .child(line(12., 16., text).text_color(rgba(0xffffffc2)))
}
fn strip(text: String, error: bool) -> Div {
    let (fill, ink) = if error {
        (rgba(0x0000003d), rgba(0xffdad6ff))
    } else {
        (rgba(0xffffff24), rgba(0xffffffe6))
    };
    line(13., 18., text)
        .px(px(14.))
        .around(10.)
        .rounded(px(12.))
        .border_1()
        .border_color(rgba(0xffffff29))
        .bg(fill)
        .text_color(ink)
}
/// `TrackingBrandPrimaryButton`, and the outlined one that cancels.
fn pill(
    id: &'static str,
    key: &str,
    filled: bool,
    enabled: bool,
    run: Run,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let label = say(cx, key);
    let (fill, edge, ink) = if filled {
        (rgba(0xffffffff), rgba(0xffffffff), rgb(0x171717))
    } else {
        (rgba(0), rgba(0xffffff73), rgb(0xffffff))
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .w_full()
        .h(px(48.))
        .px(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(edge)
        .bg(fill)
        .text_color(ink)
        .text_size(px(14. * dialog::SCALE))
        .line_height(px(18. * dialog::SCALE))
        .font_weight(FontWeight::SEMIBOLD)
        .map(|s| pressable(s, enabled, run, cx))
        .when(!enabled, |s| s.opacity(0.6))
        .child(label)
}
fn pressable(s: Stateful<Div>, enabled: bool, run: Run, cx: &Context<Player>) -> Stateful<Div> {
    if !enabled {
        return s;
    }
    s.reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_2().border_color(rgb(0x4da3ff)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
}

type Link = (&'static str, &'static str, bool, Run);
/// The links under a card. One alone keeps its own width.
fn footer(links: Vec<Link>, cx: &Context<Player>) -> Div {
    let alone = links.len() == 1;
    let shares = [0.95, 1.05, 1.55];
    let links = links
        .into_iter()
        .zip(shares)
        .map(|((id, key, enabled, run), share)| {
            let label = say(cx, key);
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .px(px(2.))
                .py(px(10.))
                .rounded(px(6.))
                .text_size(px(12. * dialog::SCALE))
                .line_height(px(14. * dialog::SCALE))
                .font_weight(FontWeight::SEMIBOLD)
                .when(!alone, |s| {
                    let s = s.flex_1().flex_grow(share);
                    s.min_w_0().text_center().truncate()
                })
                .map(|s| pressable(s, enabled, run, cx))
                .when(!enabled, |s| s.text_color(rgba(0xffffff61)))
                .when(enabled, |s| s.hover(|s| s.underline()))
                .child(label)
        });
    let row = div().flex().items_center().gap(px(2.)).min_h(px(48.));
    row.children(links)
}
fn website(id: &'static str, key: &'static str, page: &'static str) -> Link {
    (id, key, true, Box::new(move |_, cx| cx.open_url(page)))
}
/// The code of a sign-in. A click copies it.
fn code(id: &'static str, code: &str, under: Option<String>, cx: &Context<Player>) -> Stateful<Div> {
    let copy = code.to_owned();
    stack(4.)
        .id(id)
        .role(Role::Button)
        .aria_label(code.to_owned())
        .w_full()
        .px(px(18.))
        .py(px(16.))
        .rounded(px(12.))
        .border_2()
        .border_color(rgba(0))
        .bg(rgba(0xffffff1f))
        .hover(|s| s.bg(rgba(0xffffff29)))
        .map(|s| pressable(s, true, Box::new(move |v, cx| v.copy_code(copy.clone(), cx)), cx))
        .child(line(26., 34., code.to_owned()).font_weight(FontWeight::BOLD))
        .children(under.map(|under| line(13., 18., under).text_color(rgba(0xffffffc7))))
}

fn trakt_card(a: &Accounts, ui: &Ui, cx: &Context<Player>) -> Div {
    let state = &a.trakt;
    let mut parts: Vec<AnyElement> = Vec::new();
    match state.mode {
        TraktConnectionMode::Connected => {
            let name = state.username.as_deref();
            let name = name.unwrap_or(say(cx, "settings_trakt_default_user"));
            let title = fill(cx, "settings_trakt_connected_as", &[name]);
            let text = say(cx, "settings_trakt_save_actions_description");
            parts.push(identity(title, text).into_any_element());
            let sync = asks(async |data: Data| {
                let t = data.tracking();
                trakt_sync::trakt_sync_now(t.app(), t.api()).await.map(|_| None)
            });
            let (key, idle) = ("settings_trakt_sync_now", !state.is_loading && !state.is_syncing);
            parts.push(pill("trakt-sync", key, true, idle, sync, cx).into_any_element());
        }
        TraktConnectionMode::AwaitingApproval => {
            let page = state.pending_device_verification_url.clone();
            let page = page.unwrap_or_else(|| "https://trakt.tv/activate".into());
            parts.push(strong(say(cx, "settings_trakt_device_finish_sign_in")).into_any_element());
            parts.push(about(say(cx, "settings_trakt_device_instructions")).into_any_element());
            if let Some(user) = &state.pending_device_user_code {
                let copied = ui.copied.as_ref() == Some(user);
                let under = if copied {
                    say(cx, "servers_code_copied").to_owned()
                } else {
                    page.clone()
                };
                parts.push(code("trakt-code", user, Some(under), cx).into_any_element());
            }
            let open: Run = Box::new(move |_, cx| cx.open_url(&page));
            let key = "settings_trakt_open_activation";
            parts.push(pill("trakt-open", key, true, true, open, cx).into_any_element());
            let cancel = asks(async |data: Data| {
                let t = data.tracking();
                trakt::trakt_cancel_connect(t.app(), t.api()).map(|_| None)
            });
            parts.push(pill("trakt-cancel", "action_cancel", false, true, cancel, cx).into_any_element());
        }
        TraktConnectionMode::Disconnected => {
            parts.push(about(say(cx, "settings_trakt_intro_description")).into_any_element());
            let connect = asks(async |data: Data| {
                let t = data.tracking();
                trakt::trakt_connect(t.app(), t.api()).await.map(|_| None)
            });
            let key = connect_label(state.is_loading, "settings_trakt_connect");
            let button = pill("trakt-connect", key, true, !state.is_loading, connect, cx);
            parts.push(button.into_any_element());
        }
    }
    let status = state.status_message.as_ref();
    let status = status.filter(|_| state.mode != TraktConnectionMode::Connected);
    let error = state.error_message.as_ref().or(state.sync_error_message.as_ref());
    for (text, error) in [(status, false), (error, true)] {
        parts.extend(text.map(|text| strip(message(text, cx), error).into_any_element()));
    }
    if state.mode == TraktConnectionMode::Connected {
        let disconnect = opens(Open::Disconnect(Service::Trakt));
        let link = (
            "trakt-disconnect",
            "settings_trakt_disconnect",
            !state.is_loading,
            disconnect,
        );
        parts.push(footer(vec![link], cx).into_any_element());
    }
    card(TRAKT, state.mode == TraktConnectionMode::Connected, parts, cx)
}
fn connect_label(connecting: bool, key: &'static str) -> &'static str {
    if connecting { "servers_connecting" } else { key }
}

fn simkl_card(a: &Accounts, ui: &Ui, cx: &Context<Player>) -> Div {
    let state = &a.simkl.auth;
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut links = vec![website(
        "simkl-visit",
        "settings_simkl_visit",
        "https://simkl.com",
    )];
    match state.mode {
        SimklConnectionMode::Connected => {
            let name = state.username.as_deref();
            let name = name.unwrap_or(say(cx, "settings_simkl_default_user"));
            let title = fill(cx, "settings_simkl_connected_as", &[name]);
            let text = say(cx, "settings_simkl_connected_description");
            parts.push(identity(title, text).into_any_element());
            let idle = !state.is_loading && !a.simkl.is_syncing;
            let sync = asks(async |data: Data| {
                let t = data.tracking();
                simkl::simkl_sync_now(t.app(), t.api()).await.map(|_| None)
            });
            let key = "settings_simkl_sync_now";
            parts.push(pill("simkl-sync", key, true, idle, sync, cx).into_any_element());
            let disconnect = opens(Open::Disconnect(Service::Simkl));
            links.push(("simkl-disconnect", "settings_simkl_disconnect", idle, disconnect));
            let info = opens(Open::SimklInfo);
            links.push(("simkl-info", "settings_simkl_sync_info_action", true, info));
        }
        SimklConnectionMode::AwaitingApproval => {
            parts.push(strong(say(cx, "settings_simkl_pin_finish_sign_in")).into_any_element());
            parts.push(about(say(cx, "settings_simkl_pin_instructions")).into_any_element());
            if let Some(user) = &state.pending_pin_user_code {
                let under = state.pending_pin_verification_url.clone();
                parts.push(code("simkl-code", user, under, cx).into_any_element());
            }
            let idle = !state.is_loading;
            let open = asks(async |data: Data| {
                let t = data.tracking();
                Ok(simkl::simkl_resume_authorization(t.app(), t.api()))
            });
            parts
                .push(pill("simkl-open", "settings_simkl_open_pin", true, idle, open, cx).into_any_element());
            let cancel = asks(async |data: Data| {
                let t = data.tracking();
                simkl::simkl_cancel_connect(t.app(), t.api());
                Ok(None)
            });
            parts.push(pill("simkl-cancel", "action_cancel", false, idle, cancel, cx).into_any_element());
        }
        SimklConnectionMode::Disconnected => {
            parts.push(about(say(cx, "settings_simkl_sign_in_description")).into_any_element());
            let connect = asks(async |data: Data| {
                let t = data.tracking();
                Ok(simkl::simkl_connect(t.app(), t.api()))
            });
            let ready = state.credentials_configured && !state.is_loading;
            let key = connect_label(state.is_loading, "settings_simkl_connect");
            parts.push(pill("simkl-connect", key, true, ready, connect, cx).into_any_element());
            if !state.credentials_configured {
                let missing = say(cx, "settings_simkl_missing_credentials");
                parts.push(strip(missing.into(), true).into_any_element());
            }
        }
    }
    if state.pending_pin_user_code.is_some() && ui.copied == state.pending_pin_user_code {
        let copied = say(cx, "settings_simkl_pin_code_copied");
        parts.push(strip(copied.into(), false).into_any_element());
    }
    let error = state.error.map(|error| match error {
        SimklAuthError::InvalidCallback | SimklAuthError::InvalidCallbackState => {
            "settings_simkl_invalid_callback"
        }
        SimklAuthError::AuthorizationExpired => "settings_simkl_authorization_expired",
        SimklAuthError::AuthorizationRevoked => "settings_simkl_authorization_revoked",
        _ => "settings_simkl_sign_in_failed",
    });
    let error = error
        .map(str::to_owned)
        .or_else(|| a.simkl.sync_error_message.clone());
    parts.extend(error.map(|error| strip(message(&error, cx), true).into_any_element()));
    parts.push(footer(links, cx).into_any_element());
    card(SIMKL, state.mode == SimklConnectionMode::Connected, parts, cx)
}

fn mdblist_card(a: &Accounts, cx: &Context<Player>) -> Div {
    let state = &a.mdblist;
    let mut parts: Vec<AnyElement> = Vec::new();
    let mut links = vec![website(
        "mdblist-visit",
        "settings_mdblist_visit",
        "https://mdblist.com",
    )];
    match state.mode {
        MdbListConnectionMode::Connected => {
            let name = state.username.as_deref();
            let name = name.unwrap_or(say(cx, "settings_mdblist_account_fallback"));
            let title = fill(cx, "settings_mdblist_connected_as", &[name]);
            let text = say(cx, "settings_mdblist_connected_description");
            parts.push(identity(title, text).into_any_element());
            let idle = !state.is_loading && !state.is_syncing;
            let sync = asks(async |data: Data| {
                let t = data.tracking();
                mdblist::mdblist_sync_now(t.app(), t.api()).await.map(|_| None)
            });
            let key = "settings_mdblist_sync_now";
            parts.push(pill("mdblist-sync", key, true, idle, sync, cx).into_any_element());
            let disconnect = opens(Open::Disconnect(Service::MdbList));
            links.push((
                "mdblist-disconnect",
                "settings_mdblist_disconnect",
                idle,
                disconnect,
            ));
        }
        MdbListConnectionMode::AwaitingApproval => {
            parts.push(strong(say(cx, "settings_mdblist_finish_sign_in")).into_any_element());
            parts.push(about(say(cx, "settings_mdblist_approval_description")).into_any_element());
            if let Some(user) = &state.user_code {
                parts.push(code("mdblist-code", user, None, cx).into_any_element());
            }
            let idle = !state.is_loading;
            let open = asks(async |data: Data| {
                let t = data.tracking();
                Ok(mdblist::mdblist_resume_authorization(t.app(), t.api()))
            });
            let key = "settings_mdblist_open_login";
            parts.push(pill("mdblist-open", key, true, idle, open, cx).into_any_element());
            let cancel = asks(async |data: Data| {
                let t = data.tracking();
                mdblist::mdblist_cancel_connect(t.app(), t.api()).map(|_| None)
            });
            parts.push(pill("mdblist-cancel", "action_cancel", false, idle, cancel, cx).into_any_element());
        }
        MdbListConnectionMode::Disconnected => {
            parts.push(about(say(cx, "settings_mdblist_sign_in_description")).into_any_element());
            let connect = asks(async |data: Data| {
                let t = data.tracking();
                mdblist::mdblist_connect(t.app(), t.api()).await
            });
            let ready = state.credentials_configured && !state.is_loading;
            let key = connect_label(state.is_loading, "settings_mdblist_connect");
            parts.push(pill("mdblist-connect", key, true, ready, connect, cx).into_any_element());
            if !state.credentials_configured {
                let missing = say(cx, "settings_mdblist_missing_credentials");
                parts.push(strip(missing.into(), true).into_any_element());
            }
        }
    }
    let connected = state.mode == MdbListConnectionMode::Connected;
    let status = if state.is_syncing {
        Some(say(cx, "settings_mdblist_syncing").to_owned())
    } else {
        let at = state.last_synced_at_epoch_ms.filter(|_| connected);
        let at = at.map(|at| crate::locale_format::moment_text(cx, at, crate::locale_format::Moment::Stamp));
        at.map(|at| fill(cx, "settings_mdblist_last_synced", &[&at]))
    };
    parts.extend(status.map(|status| strip(status, false).into_any_element()));
    let error = state.error_message.as_ref();
    parts.extend(error.map(|error| strip(message(error, cx), true).into_any_element()));
    parts.push(footer(links, cx).into_any_element());
    card(MDBLIST, connected, parts, cx)
}

struct Preference {
    id: &'static str,
    title: &'static str,
    about: &'static str,
    /// Why another choice is in use.
    instead: Option<String>,
    value: String,
    enabled: bool,
    run: Run,
}
fn preference(row: Preference, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let quiet = rgb(dialog::TEXT_SECONDARY);
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let words = stack(2.)
        .flex_1()
        .min_w_0()
        .child(line(16., 22., row.title).font_weight(FontWeight::SEMIBOLD))
        .child(line(14., 20., row.about).text_color(quiet))
        .children(row.instead.map(|why| line(12., 16., why).text_color(accent)));
    let value = line(14., 20., row.value.clone())
        .flex_none()
        .font_weight(FontWeight::MEDIUM)
        .text_color(quiet);
    div()
        .id(row.id)
        .role(Role::Button)
        .aria_label(row.title)
        .aria_description(row.value)
        .w_full()
        .px(px(16.))
        .py(px(14.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .border_2()
        .border_color(rgba(0))
        .map(|s| pressable(s, row.enabled, row.run, cx))
        .when(row.enabled, |s| s.hover(|s| s.bg(rgba(0xffffff0a))))
        .when(!row.enabled, |s| s.opacity(0.45))
        .child(words)
        .child(value)
}
/// Rows under their label. The outer ones follow the corners of the card, which does not cut them.
fn group(title: &'static str, rows: Vec<Stateful<Div>>, a: &Desktop) -> Div {
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate().map(|(i, row)| {
        let row = row
            .when(i == 0, |row| row.rounded_t(px(23.)))
            .when(i == last, |row| row.rounded_b(px(23.)));
        div().when(i > 0, |s| s.child(controls::divider())).child(row)
    });
    controls::titled(title).child(controls::group(a).children(rows))
}

fn name_of<T: PartialEq + Copy>(options: &[Choice<T>], value: T, cx: &gpui::App) -> &'static str {
    let found = options.iter().find(|(option, ..)| *option == value);
    say(cx, found.unwrap_or(&options[0]).1)
}
fn rating_name(source: Option<Service>, cx: &gpui::App) -> &'static str {
    let key = match source {
        Some(Service::Simkl) => "tracking_source_simkl",
        Some(Service::MdbList) => "tracking_source_mdblist",
        Some(Service::Trakt) => "source_trakt",
        None => "compose_action_off",
    };
    say(cx, key)
}
fn on_off(on: bool) -> &'static str {
    if on {
        "compose_action_on"
    } else {
        "compose_action_off"
    }
}
fn days(cap: i32, cx: &gpui::App) -> String {
    let key = "trakt_days_format";
    match cap {
        0 => say(cx, "trakt_all_history").to_owned(),
        days => pattern(cx, key, say(cx, key), &[Arg::Number(days)]),
    }
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.trackers;
    let Some(accounts) = &ui.accounts else { return p };
    let used = &accounts.sources;
    let connected = |service| used.connected_providers.contains(&service);
    let cards = stack(16.)
        .child(trakt_card(accounts, ui, cx))
        .child(simkl_card(accounts, ui, cx))
        .child(mdblist_card(accounts, cx));
    let instead = |chosen: &str, used: &str| {
        (chosen != used).then(|| fill(cx, "settings_tracking_source_fallback", &[chosen, used]))
    };
    let row = |id, title, about, chosen: &'static str, value: &'static str, open| Preference {
        id,
        title: say(cx, title),
        about: say(cx, about),
        instead: instead(chosen, value),
        value: value.into(),
        enabled: true,
        run: opens(open),
    };
    let related = name_of(&RELATED, used.more_like_this_source, cx);
    let mut rows = vec![
        row(
            "tracking-library",
            "trakt_library_source_title",
            "trakt_library_source_subtitle",
            name_of(&LIBRARY, used.library_source_mode, cx),
            name_of(&LIBRARY, used.effective_library_source_mode, cx),
            Open::Library,
        ),
        row(
            "tracking-progress",
            "trakt_watch_progress_title",
            "trakt_watch_progress_subtitle",
            name_of(&PROGRESS, used.watch_progress_source, cx),
            name_of(&PROGRESS, used.effective_watch_progress_source, cx),
            Open::Progress,
        ),
        row(
            "tracking-related",
            "trakt_more_like_this_source_title",
            "trakt_more_like_this_source_subtitle",
            related,
            related,
            Open::Related,
        ),
    ];
    if connected(Service::Simkl) || connected(Service::MdbList) {
        rows.push(row(
            "tracking-ratings",
            "settings_tracking_ratings",
            "settings_tracking_ratings_description",
            rating_name(used.rating_source, cx),
            rating_name(used.rating_source.filter(|source| connected(*source)), cx),
            Open::Ratings,
        ));
    }
    let rows = rows.into_iter().map(|row| preference(row, a, cx)).collect();
    let mut p = p
        .gap(px(24.))
        .child(controls::titled(say(cx, "settings_tracking_services")).child(cards))
        .child(group(say(cx, "settings_tracking_data_sources"), rows, a));
    if accounts.trakt.mode == TraktConnectionMode::Connected {
        let kept = used.effective_watch_progress_source == ProgressSource::Trakt;
        let text = if kept {
            "trakt_continue_watching_subtitle"
        } else {
            "settings_tracking_trakt_progress_required"
        };
        let window = Preference {
            id: "tracking-window",
            title: say(cx, "trakt_continue_watching_window"),
            about: say(cx, text),
            instead: None,
            value: days(used.continue_watching_days_cap, cx),
            enabled: kept,
            run: opens(Open::Window),
        };
        let shown = accounts.trakt.comments_enabled;
        let comments = Preference {
            id: "tracking-comments",
            title: say(cx, "settings_trakt_comments"),
            about: say(cx, "settings_trakt_comments_description"),
            instead: None,
            value: say(cx, on_off(shown)).into(),
            enabled: true,
            run: asks(move |data: Data| async move {
                let t = data.tracking();
                let changed = trakt::trakt_comments_set(t.app(), t.api(), !shown).await;
                changed.map(|_| None)
            }),
        };
        let rows = vec![preference(window, a, cx), preference(comments, a, cx)];
        p = p.child(group(say(cx, "settings_tracking_viewing_discovery"), rows, a));
    }
    if accounts.mdblist.mode == MdbListConnectionMode::Connected {
        let (lists, loading) = &accounts.lists;
        let count = |count: usize| Arg::Number(i32::try_from(count).unwrap_or(i32::MAX));
        let shown = lists.iter().filter(|list| list.visible).count();
        let key = "settings_mdblist_library_lists_summary";
        let summary = match (lists.is_empty(), loading) {
            (false, _) => pattern(cx, key, say(cx, key), &[count(shown), count(lists.len())]),
            (true, true) => "…".to_owned(),
            (true, false) => String::new(),
        };
        let lists = Preference {
            id: "tracking-lists",
            title: say(cx, "settings_mdblist_library_lists"),
            about: say(cx, "settings_mdblist_library_lists_description"),
            instead: None,
            value: summary,
            enabled: true,
            run: opens(Open::Lists),
        };
        let patch = |next| Patch {
            mdblist_watched_threshold_percent: Some(next),
            ..Default::default()
        };
        let threshold = threshold("mdblist", used.mdblist_watched_threshold_percent, patch, cx);
        let rows = vec![preference(lists, a, cx), threshold];
        p = p.child(group(say(cx, "settings_tracking_mdblist_section"), rows, a));
    }
    if accounts.simkl.auth.mode == SimklConnectionMode::Connected {
        let choice = |id, title, about, value: &'static str, open| Preference {
            id,
            title: say(cx, title),
            about: say(cx, about),
            instead: None,
            value: value.into(),
            enabled: true,
            run: opens(open),
        };
        let ids = choice(
            "tracking-anime-ids",
            "settings_tracking_anime_id_title",
            "settings_tracking_anime_id_subtitle",
            name_of(&ANIME_IDS, used.simkl_anime_id_preference, cx),
            Open::AnimeIds,
        );
        let patch = |next| Patch {
            simkl_watched_threshold_percent: Some(next),
            ..Default::default()
        };
        let threshold = threshold("simkl", used.simkl_watched_threshold_percent, patch, cx);
        let rewatches = choice(
            "tracking-rewatches",
            "settings_tracking_rewatch_title",
            "settings_tracking_rewatch_subtitle",
            name_of(&REWATCHES, used.simkl_rewatch_mode, cx),
            Open::Rewatches,
        );
        let rows = vec![preference(ids, a, cx), threshold, preference(rewatches, a, cx)];
        p = p.child(group(say(cx, "settings_tracking_anime_section"), rows, a));
    }
    p
}

/// `CompletionThresholdRow`: where an MDBList or Simkl playback counts as finished.
fn threshold(
    whose: &'static str,
    percent: i32,
    patch: impl Fn(i32) -> Patch + Copy + 'static,
    cx: &Context<Player>,
) -> Stateful<Div> {
    let step = |id: &'static str, sign: &'static str, next: i32| {
        let change: Run = Box::new(move |v, cx| v.change_tracking(patch(next), cx));
        div()
            .id((whose, u64::from(id == "more")))
            .role(Role::Button)
            .aria_label(sign)
            .size(px(36.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .border_2()
            .border_color(rgba(0))
            .bg(rgba(0xffffff14))
            .map(|s| pressable(s, (80..=100).contains(&next), change, cx))
            .child(sign)
    };
    let title = line(15., 22., say(cx, "settings_tracking_completion_title"));
    let text = line(12., 16., say(cx, "settings_tracking_completion_subtitle"));
    div()
        .id((whose, 2u64))
        .px(px(18.))
        .py(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(title.font_weight(FontWeight::MEDIUM))
                .child(text.text_color(rgb(dialog::TEXT_SECONDARY))),
        )
        .child(step("less", "−", percent - 1))
        .child(div().w(px(48.)).text_center().child(format!("{percent}%")))
        .child(step("more", "+", percent + 1))
}

struct Pick {
    title: String,
    about: Option<&'static str>,
    /// What has to happen before it can be chosen.
    first: Option<String>,
    chosen: bool,
    run: Run,
}
impl Pick {
    fn patch(title: String, about: Option<&'static str>, chosen: bool, patch: Patch) -> Self {
        Self {
            title,
            about,
            first: None,
            chosen,
            run: Box::new(move |v, cx| v.change_tracking(patch.clone(), cx)),
        }
    }
}
fn picks(rows: Vec<Pick>, a: &Desktop, cx: &Context<Player>) -> Stateful<Div> {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let rows = rows.into_iter().enumerate().map(|(i, row)| {
        let (edge, fill) = if row.chosen {
            (accent, rgba(0xf5f7f81a))
        } else {
            (rgba(0xf5f7f81f), rgba(0xf5f7f80a))
        };
        let texts = row.about.map(str::to_owned).into_iter().chain(row.first.clone());
        stack(2.)
            .id(("tracking-pick", i))
            .role(Role::RadioButton)
            .aria_label(row.title.clone())
            .aria_selected(row.chosen)
            .flex_none()
            .w_full()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(14.))
            .border_1()
            .border_color(edge)
            .bg(fill)
            .map(|s| pressable(s, row.first.is_none(), row.run, cx))
            .when(row.first.is_some(), |s| s.opacity(0.38))
            .child(line(15., 22., row.title).font_weight(FontWeight::SEMIBOLD))
            .children(texts.map(|text| line(13., 18., text).text_color(rgb(dialog::TEXT_SECONDARY))))
    });
    stack(8.)
        .id("tracking-picks")
        .max_h(px(420.))
        .overflow_y_scroll()
        .steer(gpui::Axis::Vertical, cx)
        .children(rows)
}
fn choices<T: PartialEq + Copy>(
    options: &[Choice<T>],
    chosen: T,
    patch: impl Fn(T) -> Patch,
    cx: &gpui::App,
) -> Vec<Pick> {
    let pick = |(value, title, about): &Choice<T>| {
        let title = say(cx, title).to_owned();
        Pick::patch(title, Some(say(cx, about)), chosen == *value, patch(*value))
    };
    options.iter().map(pick).collect()
}

pub(in crate::desktop) fn overlay(
    a: &Desktop,
    window: &Window,
    cx: &Context<Player>,
) -> Option<Stateful<Div>> {
    let ui = &a.native_settings.trackers;
    let (open, focus) = ui.open.as_ref()?;
    let accounts = ui.accounts.as_ref()?;
    let used = &accounts.sources;
    let close = |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
        v.close_tracker_dialog(window, cx);
    };
    let mut buttons = vec![dialog::Button::plain(say(cx, "action_cancel"), close)];
    let mut texts: Vec<String> = Vec::new();
    let mut rows = Vec::new();
    let title = match *open {
        Open::Library => {
            texts.push(say(cx, "trakt_library_source_dialog_subtitle").into());
            let patch = |value| Patch {
                library_source_mode: Some(value),
                ..Default::default()
            };
            rows = choices(&LIBRARY, used.library_source_mode, patch, cx);
            say(cx, "trakt_library_source_dialog_title").to_owned()
        }
        Open::Progress => {
            texts.push(say(cx, "tracking_watch_progress_dialog_subtitle").into());
            let patch = |value| Patch {
                watch_progress_source: Some(value),
                ..Default::default()
            };
            rows = choices(&PROGRESS, used.watch_progress_source, patch, cx);
            say(cx, "trakt_watch_progress_dialog_title").to_owned()
        }
        Open::Related => {
            texts.push(say(cx, "trakt_more_like_this_source_dialog_subtitle").into());
            let patch = |value| Patch {
                more_like_this_source: Some(value),
                ..Default::default()
            };
            rows = choices(&RELATED, used.more_like_this_source, patch, cx);
            say(cx, "trakt_more_like_this_source_dialog_title").to_owned()
        }
        Open::Window => {
            texts.push(say(cx, "trakt_cw_window_subtitle").into());
            let pick = |cap| {
                let patch = Patch {
                    continue_watching_days_cap: Some(cap),
                    ..Default::default()
                };
                Pick::patch(days(cap, cx), None, used.continue_watching_days_cap == cap, patch)
            };
            rows = DAYS.map(pick).into();
            say(cx, "trakt_cw_window_title").to_owned()
        }
        Open::Ratings => {
            texts.push(say(cx, "settings_tracking_ratings_picker_subtitle").into());
            let there = |service| used.connected_providers.contains(&service);
            let chosen = used.rating_source.filter(|source| there(*source));
            let pick = |(value, about): (Option<Service>, &str)| {
                let patch = Patch {
                    rating_source: Some(value),
                    ..Default::default()
                };
                let name = rating_name(value, cx);
                let missing = value.is_some_and(|value| !there(value));
                Pick {
                    first: missing.then(|| fill(cx, "settings_tracking_connect_first", &[name])),
                    ..Pick::patch(name.into(), Some(say(cx, about)), chosen == value, patch)
                }
            };
            let options = [
                (None, "settings_tracking_ratings_off_description"),
                (
                    Some(Service::Trakt),
                    "settings_tracking_ratings_trakt_description",
                ),
                (
                    Some(Service::Simkl),
                    "settings_tracking_ratings_simkl_description",
                ),
                (
                    Some(Service::MdbList),
                    "settings_tracking_ratings_mdblist_description",
                ),
            ];
            rows = options.map(pick).into();
            say(cx, "settings_tracking_ratings").to_owned()
        }
        Open::Lists => {
            texts.push(say(cx, "settings_mdblist_library_lists_description").into());
            texts.extend(ui.list_error.clone());
            let (lists, loading) = &accounts.lists;
            if lists.is_empty() && !loading {
                texts.push(say(cx, "settings_mdblist_library_lists_empty").into());
            }
            let pick = |list: &MdbListLibraryListOption| {
                let (key, shown) = (list.key.clone(), list.visible);
                Pick {
                    title: list.name.clone(),
                    about: Some(say(cx, on_off(shown))),
                    first: None,
                    chosen: shown,
                    run: Box::new(move |v, cx| v.show_mdblist_list(key.clone(), !shown, cx)),
                }
            };
            rows = lists.iter().map(pick).collect();
            buttons = vec![dialog::Button::plain(say(cx, "action_close"), close)];
            say(cx, "settings_mdblist_library_lists").to_owned()
        }
        Open::AnimeIds => {
            texts.push(say(cx, "settings_tracking_anime_id_dialog_subtitle").into());
            let patch = |value| Patch {
                simkl_anime_id_preference: Some(value),
                ..Default::default()
            };
            rows = choices(&ANIME_IDS, used.simkl_anime_id_preference, patch, cx);
            say(cx, "settings_tracking_anime_id_dialog_title").to_owned()
        }
        Open::Rewatches => {
            texts.push(say(cx, "settings_tracking_rewatch_dialog_subtitle").into());
            let none = |_| Patch::default();
            let choices = choices(&REWATCHES, used.simkl_rewatch_mode, none, cx).into_iter();
            let picked = |(pick, (mode, ..)): (Pick, Choice<Rewatch>)| Pick {
                run: Box::new(move |v, cx| v.choose_rewatches(mode, cx)),
                ..pick
            };
            rows = choices.zip(REWATCHES).map(picked).collect();
            say(cx, "settings_tracking_rewatch_dialog_title").to_owned()
        }
        Open::RewatchPlan => {
            texts.push(say(cx, "settings_tracking_rewatch_pro_description").into());
            let upgrade = |_: &mut Player, _: &mut Window, cx: &mut Context<Player>| {
                cx.open_url("https://simkl.com/vip/")
            };
            buttons = vec![
                dialog::Button::plain(say(cx, "settings_tracking_rewatch_pro_not_now"), close),
                dialog::Button::accent(say(cx, "settings_tracking_rewatch_pro_upgrade"), upgrade),
            ];
            say(cx, "settings_tracking_rewatch_pro_title").to_owned()
        }
        Open::SimklInfo => {
            let key = "settings_simkl_sync_info_description";
            texts.push(pattern(cx, key, say(cx, key), &[Arg::Number(15)]));
            texts.push(say(cx, "settings_simkl_sync_info_activity").into());
            texts.push(say(cx, "settings_simkl_sync_info_manual").into());
            texts.push(say(cx, "settings_simkl_sync_info_library_statuses").into());
            let docs = |_: &mut Player, _: &mut Window, cx: &mut Context<Player>| {
                cx.open_url("https://api.simkl.org/guides/sync")
            };
            buttons = vec![
                dialog::Button::plain(say(cx, "settings_simkl_sync_info_docs"), docs),
                dialog::Button::accent(say(cx, "action_close"), close),
            ];
            say(cx, "settings_simkl_sync_info_title").to_owned()
        }
        Open::Disconnect(service) => {
            let text = match service {
                Service::Trakt => "settings_trakt_disconnect_description",
                Service::Simkl => "settings_simkl_disconnect_description",
                Service::MdbList => "settings_mdblist_disconnect_description",
            };
            texts.push(say(cx, text).into());
            let disconnect = async move |data: Data| {
                let t = data.tracking();
                let (app, api) = (t.app(), t.api());
                match service {
                    Service::Trakt => trakt::trakt_disconnect(app, api).await.map(|_| None),
                    Service::Simkl => {
                        simkl::simkl_disconnect(app, api);
                        Ok(None)
                    }
                    Service::MdbList => mdblist::mdblist_disconnect(app, api).await.map(|_| None),
                }
            };
            let label = say(cx, "settings_trakt_disconnect");
            buttons.push(dialog::Button::danger(label, move |v, window, cx| {
                v.close_tracker_dialog(window, cx);
                v.ask_tracker(disconnect, cx);
            }));
            let name = rating_name(Some(service), cx);
            fill(cx, "settings_tracking_disconnect_title", &[name])
        }
    };
    let saving = ui.list_saving;
    let body = (!rows.is_empty()).then(|| picks(rows, a, cx).when(saving, |s| s.opacity(0.6)));
    let panel = dialog::Panel {
        id: "tracking-dialog",
        title: title.into(),
        text: Some(stack(10.).children(texts).into_any_element()),
        body: body.map(IntoElement::into_any_element),
        buttons,
    };
    Some(dialog::panel(panel, focus, close, a, window, cx))
}
