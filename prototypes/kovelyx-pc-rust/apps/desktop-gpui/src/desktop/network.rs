//! Whether there is a connection (`networkStatus.svelte.ts`). A page that could not load says that
//! it is missing, and loads by itself once it is back.
use super::*;
use crate::{locale::resource, services::addon_manifests::Installed};
use nuvio_net::{HttpClient, NetConfig};

/// `PUBLIC_PROBE_PRIMARY` and `PUBLIC_PROBE_FALLBACK`: that one of them answers is enough.
const PROBES: [&str; 2] = [
    "https://www.gstatic.com/generate_204",
    "https://cloudflare.com/cdn-cgi/trace",
];
const PATIENCE: Duration = Duration::from_millis(4_500);
/// How long after the window came back it is looked at, and how long until a loss is confirmed.
const SETTLES: Duration = Duration::from_secs(6);
const CONFIRMS: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Condition {
    #[default]
    Unknown,
    Online,
    Offline,
}
#[derive(Default)]
pub(crate) struct Network {
    now: Condition,
    looking: bool,
    /// Asked for while it was looked at: once more, with this confirmation.
    again: Option<bool>,
    soon: Option<gpui::Task<()>>,
}
impl Network {
    pub(super) fn is_offline(&self) -> bool {
        self.now == Condition::Offline
    }
}

async fn answers() -> bool {
    // No test leaves this computer.
    if cfg!(test) {
        return true;
    }
    let Ok(http) = HttpClient::new(NetConfig::default()) else {
        return false;
    };
    for probe in PROBES {
        if http.probe_reachable(probe, PATIENCE).await {
            return true;
        }
    }
    false
}

/// What a page that could not load says, when it is for want of a connection
/// (`NuvioNetworkOfflineCard`).
pub(super) fn missing(a: &Desktop, cx: &gpui::App) -> Option<(&'static str, &'static str)> {
    let said = |key| resource(cx, key, "");
    a.network.is_offline().then(|| {
        (
            said("network_no_internet_connection"),
            said("details_check_connection"),
        )
    })
}

impl Player {
    /// `requestForegroundNetworkRefresh`.
    pub(crate) fn look_at_network_soon(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        a.network.soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLES).await;
            let _ = this.update(cx, |v, cx| v.look_at_network(true, cx));
        }));
    }

    /// `requestNetworkRefresh`. With `confirm`, a loss is looked at twice before it is believed.
    pub(super) fn look_at_network(&mut self, confirm: bool, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        if a.network.looking {
            let twice = a.network.again.unwrap_or_default();
            a.network.again = Some(twice || confirm);
            return;
        }
        a.network.looking = true;
        let twice = confirm && a.network.now == Condition::Online;
        let asked = rt().spawn(async move {
            answers().await
                || twice && {
                    tokio::time::sleep(CONFIRMS).await;
                    answers().await
                }
        });
        cx.spawn(async move |this, cx| {
            let online = asked.await.unwrap_or(false);
            let _ = this.update(cx, |v, cx| v.network_is(online, cx));
        })
        .detach();
    }

    fn network_is(&mut self, online: bool, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        let was_offline = a.network.is_offline();
        a.network.looking = false;
        a.network.now = if online {
            Condition::Online
        } else {
            Condition::Offline
        };
        if let Some(confirm) = a.network.again.take() {
            self.look_at_network(confirm, cx);
        }
        if online && was_offline {
            self.network_returned(cx);
        }
        cx.notify();
    }

    /// Reads the manifests again when no addon gave one (`AddonRepository.refreshAll`).
    pub(super) fn ask_addons_again(&mut self) {
        if let Some(data) = &self.app().data
            && data.installed_addons() == Ok(Installed::Unreachable)
        {
            rt().spawn(data.read_all_manifests());
        }
    }

    /// What could not be loaded is loaded now.
    fn network_returned(&mut self, cx: &mut Context<Self>) {
        self.ask_addons_again();
        let a = self.app();
        a.artwork.try_again();
        if let Some(sync) = &a.sync {
            sync.foreground();
        }
        match a.page {
            Page::Section(Section::Home) => self.refresh_home(true, cx),
            Page::Section(Section::Library) => self.retry_library(cx),
            Page::Section(Section::Search) if a.fields.search.trim().is_empty() => {
                self.refresh_discover(true, cx);
            }
            Page::Section(Section::Search) => self.start_search(true, cx),
            // Another page reads its data when it is opened.
            _ => self.app().home.complete = false,
        }
    }
}
