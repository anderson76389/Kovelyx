//! Settings → Media → Media servers (`MediaServersPage.svelte`, `MediaServerPage.svelte`): the servers
//! of the profile, and what is taken from each.
use super::controls::{Dialog, Row, card, fill, group, label, say, titled, words};
use super::*;
use crate::{
    locale_format::Arg,
    services::media_servers::{ConnectionView, Servers, failure, message_key},
};
use gpui::Rgba;
use nuvio_engines::servers::{
    ALL_SERVER_PROVIDERS, EMBY_ID, JELLYFIN_ID, PLEX_ID, SILO_ID, ServerFailure, models::ServerCapability,
    server_provider_by_id,
};
use nuvio_gpui_tracking::servers::ServerUpdatePatch as Patch;

pub(super) const ALL: &str = "Media servers";
pub(super) const ONE: &str = "Media server";
const WARNING: u32 = 0xffb74d;

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    list: Option<Servers>,
    /// The one whose page is open.
    open: Option<String>,
    refreshing: bool,
    /// How many times the list was asked for or changed. A list that was read before is old.
    asked: u64,
    /// The last change that is being saved. The next one waits for it.
    saving: Option<tokio::task::JoinHandle<()>>,
    /// The code of a sign-in that was copied.
    pub(super) copied: Option<String>,
    pub(super) sign_in: Option<sign_in::Open>,
}
impl Ui {
    #[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
    pub(in crate::desktop) fn connections(&self) -> &[ConnectionView] {
        self.list.as_ref().map_or(&[], |list| &list.connections)
    }
}

/// `identity`.
fn identity(server: &ConnectionView, cx: &gpui::App) -> String {
    let with = [Arg::Text(&server.provider_name), Arg::Text(&server.user_name)];
    fill(cx, "servers_signed_in_as", &with)
}
/// `status`: why nothing comes from the server.
fn status(
    server: &ConnectionView,
    failure: Option<&ServerFailure>,
    cx: &gpui::App,
) -> Option<(&'static str, Rgba)> {
    if !server.enabled {
        return Some((say(cx, "servers_status_disabled"), rgb(dialog::MUTED)));
    }
    match failure? {
        ServerFailure::AuthRequired => Some((say(cx, "servers_status_auth"), rgb(dialog::DANGER))),
        ServerFailure::Unreachable => Some((say(cx, "servers_status_unreachable"), rgb(WARNING))),
        _ => None,
    }
}
fn opened(a: &Desktop) -> Option<&ConnectionView> {
    let ui = &a.native_settings.servers;
    let id = ui.open.as_ref()?;
    let mut servers = ui.list.as_ref()?.connections.iter();
    servers.find(|server| server.id == *id)
}

type Done = std::result::Result<(), String>;
impl Player {
    pub(in crate::desktop) fn load_servers(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        a.native_settings.servers.refreshing = false;
        self.read_servers(cx);
    }
    /// Shows what is saved now. The page of a server that is gone closes.
    pub(in crate::desktop) fn read_servers(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(data) = a.data.clone() else {
            return;
        };
        let profile = data.profile;
        a.native_settings.servers.asked += 1;
        let asked = a.native_settings.servers.asked;
        let read = rt().spawn(async move { data.media_servers().await });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(list)) = read.await else { return };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let current = a.data.as_ref().is_some_and(|data| data.profile == profile);
                let ui = &a.native_settings.servers;
                let saving = ui.saving.as_ref().is_some_and(|saving| !saving.is_finished());
                if !current || ui.asked != asked || saving {
                    return;
                }
                a.native_settings.servers.list = Some(list);
                let here = matches!(&a.page, Page::Setting(open) if open == ONE);
                if here && opened(a).is_none() {
                    v.back_screen(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn server_work<F>(
        &mut self,
        work: impl FnOnce(Data) -> F,
        then: impl FnOnce(&mut Self, Done, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = Done> + Send + 'static,
    {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let profile = data.profile;
        let work = rt().spawn(work(data));
        cx.spawn(async move |this, cx| {
            let done = work.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |v, cx| {
                let open = v.desktop.as_ref().and_then(|a| a.data.as_ref());
                if open.is_some_and(|data| data.profile == profile) {
                    // The rows of the servers are on Home too.
                    v.app().home.complete = false;
                    then(v, done, cx);
                    v.read_servers(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }
    /// Shows a change of the open server before it is saved.
    fn change_server(
        &mut self,
        show: impl FnOnce(&mut ConnectionView),
        patch: impl FnOnce(String) -> Patch,
        cx: &mut Context<Self>,
    ) {
        let ui = &mut self.app().native_settings.servers;
        let Some(id) = ui.open.clone() else { return };
        let mut servers = ui.list.iter_mut().flat_map(|list| &mut list.connections);
        if let Some(server) = servers.find(|server| server.id == id) {
            show(server);
        }
        let patch = patch(id);
        self.save_server(async move |data: Data| data.change_media_server(patch).await, cx);
    }
    /// Runs `work` after the changes that are being saved, so that the last one stays.
    fn save_server<F>(&mut self, work: impl FnOnce(Data) -> F + Send + 'static, cx: &mut Context<Self>)
    where
        F: Future<Output = Done> + Send + 'static,
    {
        let ui = &mut self.app().native_settings.servers;
        ui.asked += 1;
        let before = ui.saving.take();
        let (done, result) = tokio::sync::oneshot::channel();
        let work = move |data: Data| async move {
            if let Some(before) = before {
                let _ = before.await;
            }
            let _ = done.send(work(data).await);
        };
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.app().native_settings.servers.saving = Some(rt().spawn(work(data)));
        let saved = async move |_: Data| result.await.unwrap_or_else(|error| Err(error.to_string()));
        self.server_work(saved, |_, _, _| {}, cx);
    }
    fn choose_server_library(&mut self, library: String, selected: bool, cx: &mut Context<Self>) {
        let ui = &mut self.app().native_settings.servers;
        let Some(id) = ui.open.clone() else { return };
        let servers = ui.list.iter_mut().flat_map(|list| &mut list.connections);
        let mut libraries = servers
            .filter(|server| server.id == id)
            .flat_map(|server| &mut server.libraries);
        if let Some(shown) = libraries.find(|shown| shown.id == library) {
            shown.selected = selected;
        }
        let work = async move |data: Data| data.set_media_server_library(&id, &library, selected).await;
        self.save_server(work, cx);
    }
    fn refresh_server(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.app().native_settings.servers;
        let Some(id) = ui.open.clone().filter(|_| !ui.refreshing) else {
            return;
        };
        ui.refreshing = true;
        self.server_work(
            async move |data| data.refresh_media_server(&id).await,
            |v, done, cx| {
                v.app().native_settings.servers.refreshing = false;
                if let Some(why) = done.err().and_then(|code| failure(&code)) {
                    let why = say(cx, message_key(why)).to_owned();
                    v.app().notify(why);
                }
            },
            cx,
        );
    }
    pub(in crate::desktop) fn remove_server(&mut self, id: String, cx: &mut Context<Self>) {
        let playing = self.app().active.as_ref();
        let playing = playing.and_then(|playback| playback.server.as_ref());
        if playing.is_some_and(|server| server.lease.connection_id() == id) {
            self.stop(cx);
        }
        self.server_work(
            async move |data| data.remove_media_server(&id).await,
            |_, _, _| {},
            cx,
        );
    }
    pub(super) fn open_server(&mut self, id: String, cx: &mut Context<Self>) {
        self.app().native_settings.servers.open = Some(id);
        self.app().native_settings.servers.refreshing = false;
        self.open_setting(ONE, cx);
    }
}

pub(super) fn all(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(list) = &a.native_settings.servers.list else {
        return p;
    };
    let row = |server: &ConnectionView| {
        let id = server.id.clone();
        let mut about = identity(server, cx);
        if let Some((status, _)) = status(server, list.failures.get(&id), cx) {
            about = format!("{about} · {status}");
        }
        let open = move |v: &mut Player, cx: &mut Context<Player>| v.open_server(id.clone(), cx);
        Row::open(format!("server-{}", server.id), server.name.clone(), about, open).icon("material:dns")
    };
    let mut servers = titled(say(cx, "servers_section_connected"));
    servers = if list.connections.is_empty() {
        let empty = words(14., 20.)
            .px(px(16.))
            .around(14.)
            .text_color(rgb(dialog::MUTED));
        servers.child(group(a).child(empty.child(say(cx, "servers_empty"))))
    } else {
        servers.child(card(list.connections.iter().map(row).collect(), a, cx))
    };
    let add = |provider: &nuvio_engines::servers::ServerProviderInfo| {
        let id = provider.id;
        let about = match id {
            PLEX_ID => say(cx, "plex_add_description").to_owned(),
            SILO_ID => say(cx, "silo_add_description").to_owned(),
            _ => fill(cx, "servers_add_description", &[Arg::Text(provider.display_name)]),
        };
        let row = Row::open(format!("add-{id}"), provider.display_name, about, move |v, cx| {
            sign_in::open(v, id, None, cx)
        });
        row.logo(match id {
            JELLYFIN_ID => "server-jellyfin.png",
            EMBY_ID => "server-emby.svg",
            PLEX_ID => "server-plex.svg",
            _ => "server-silo.svg",
        })
    };
    let add = ALL_SERVER_PROVIDERS.iter().map(add).collect();
    p.child(servers)
        .child(titled(say(cx, "servers_section_add")).child(card(add, a, cx)))
}

pub(super) fn one(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.servers;
    let (Some(server), Some(list)) = (opened(a), &ui.list) else {
        return p;
    };
    let quiet = rgb(dialog::TEXT_SECONDARY);
    let head = group(a)
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            words(16., 22.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(server.name.clone()),
        )
        .child(words(14., 20.).text_color(quiet).child(identity(server, cx)))
        .child(
            words(12., 16.)
                .text_color(rgb(dialog::MUTED))
                .child(server.address.clone()),
        )
        .children(
            status(server, list.failures.get(&server.id), cx)
                .map(|(text, ink)| words(12., 16.).text_color(ink).child(text)),
        );
    let provider = server_provider_by_id(&server.provider_id);
    let can = |capability| provider.is_some_and(|provider| provider.capabilities.contains(&capability));
    let named = |key: &str| fill(cx, key, &[Arg::Text(&server.provider_name)]);
    let mut options = vec![Row::switch(
        "server-enabled",
        say(cx, "servers_enabled"),
        say(cx, "servers_enabled_description"),
        server.enabled,
        |on, v, cx| {
            let patch = |id| patch(id, Some(on), None, None);
            v.change_server(|server| server.enabled = on, patch, cx)
        },
    )];
    if can(ServerCapability::ExternalIdLookup) {
        let row = Row::switch(
            "server-metadata",
            say(cx, "servers_catalog_metadata"),
            named("servers_catalog_metadata_description"),
            server.use_catalog_metadata,
            |on, v, cx| {
                let patch = |id| patch(id, None, Some(on), None);
                v.change_server(|server| server.use_catalog_metadata = on, patch, cx)
            },
        );
        options.push(row.enabled(server.enabled));
    }
    if can(ServerCapability::UserStateRead) {
        let row = Row::switch(
            "server-progress",
            say(cx, "servers_import_watch_state"),
            named("servers_import_watch_state_description"),
            server.import_watch_state,
            |on, v, cx| {
                let patch = |id| patch(id, None, None, Some(on));
                v.change_server(|server| server.import_watch_state = on, patch, cx)
            },
        );
        options.push(row.enabled(server.enabled));
    }
    let library = |library: &nuvio_engines::servers::ServerLibrary| {
        let id = library.id.clone();
        Row::switch(
            format!("server-library-{id}"),
            library.name.clone(),
            "",
            library.selected,
            move |on, v, cx| v.choose_server_library(id.clone(), on, cx),
        )
        .enabled(server.enabled)
    };
    let libraries: Vec<_> = server.libraries.iter().map(library).collect();
    let about = if libraries.is_empty() {
        "servers_no_libraries"
    } else {
        "servers_libraries_description"
    };
    let head_of_libraries = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(label(say(cx, "servers_libraries")))
        .child(
            words(12., 16.)
                .px(px(24.))
                .text_color(rgb(dialog::MUTED))
                .child(say(cx, about)),
        );
    let libraries = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(head_of_libraries)
        .when(!libraries.is_empty(), |s| s.child(card(libraries, a, cx)));
    let refresh = Row::open(
        "server-refresh",
        say(cx, "servers_refresh_libraries"),
        "",
        |v, cx| v.refresh_server(cx),
    );
    let refresh = refresh
        .icon("material:sync")
        .enabled(server.enabled && !ui.refreshing);
    let again = Row::open("server-again", say(cx, "servers_sign_in_again"), "", |v, cx| {
        let Some(server) = opened(v.app()) else { return };
        let Some(provider) = server_provider_by_id(&server.provider_id) else {
            return;
        };
        let known = (server.address.clone(), server.user_name.clone());
        sign_in::open(v, provider.id, Some(known), cx);
    });
    let turning = ui.refreshing.then(|| {
        div()
            .absolute()
            .top(px(26.))
            .right(px(18.))
            .child(toast::indicator("server-refreshing", 16., Duration::ZERO, a))
    });
    let actions = vec![refresh, again.icon("material:lock")];
    let danger = dialog::DANGER;
    let remove = say(cx, "servers_remove");
    let remove = words(14., 20.)
        .boxed()
        .id("server-remove")
        .role(Role::Button)
        .aria_label(remove)
        .w_full()
        .min_h(px(48.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(24.))
        .border_2()
        .border_color(gpui::rgba(0))
        .text_color(rgb(danger))
        .font_weight(FontWeight::MEDIUM)
        .reach(cx)
        .cursor_pointer()
        .hover(move |s| s.bg(gpui::rgba(danger << 8 | 20)))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(|v, _, _, cx| v.ask_setting(removal, cx)))
        .child(remove);
    p.child(head)
        .child(card(options, a, cx))
        .child(libraries)
        .child(
            div()
                .relative()
                .w_full()
                .child(card(actions, a, cx))
                .children(turning),
        )
        .child(remove)
}
fn patch(
    id: String,
    enabled: Option<bool>,
    use_catalog_metadata: Option<bool>,
    import_watch_state: Option<bool>,
) -> Patch {
    Patch {
        id,
        enabled,
        use_catalog_metadata,
        import_watch_state,
    }
}

fn removal(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let name = opened(a).map_or("", |server| server.name.as_str());
    Dialog {
        title: say(cx, "servers_remove_confirm_title").into(),
        message: fill(cx, "servers_remove_confirm_message", &[Arg::Text(name)]),
        buttons: vec![
            dialog::Button::plain(say(cx, "action_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "servers_remove"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
                if let Some(id) = v.app().native_settings.servers.open.clone() {
                    v.remove_server(id, cx);
                }
            }),
        ],
        ..Default::default()
    }
}
