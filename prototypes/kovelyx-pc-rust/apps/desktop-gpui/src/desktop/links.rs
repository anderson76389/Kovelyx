//! Apply app links only under a selected, unlocked profile. Installing an addon or joining
//! a party always needs a subsequent explicit user action; no URL is forwarded to libmpv.
use super::*;
use nuvio_core::deep_link::AppDeepLink;

impl Player {
    pub(crate) fn receive_app_link(&mut self, link: AppDeepLink, cx: &mut Context<Self>) {
        self.pending_link = Some(link); // latest request wins, bounded storage
        if self.commands.is_some() {
            self.control_notice = Some(("Close playback to open the app link.", Instant::now()));
            cx.notify();
        } else if self.desktop.is_none() {
            self.start_desktop(cx);
        } else {
            self.dispatch_app_link(cx);
        }
    }
    pub(super) fn profile_ready(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if let Some(data) = &a.data {
            a.artwork.memory_budget(data.performance.memory_mib, cx);
        }
        self.look_at_network(false, cx);
        self.start_sync(cx);
        self.start_tracking(cx);
        self.begin_party(cx);
        self.read_looks(cx);
        if self.pending_link.is_some() {
            self.app().navigate(Page::Section(Section::Home), false);
            if self.dispatch_app_link(cx) {
                return;
            }
        }
        self.section(Section::Home, cx)
    }
    pub(crate) fn dismiss_player(&mut self, cx: &mut Context<Self>) {
        self.stop(cx);
        self.restore_player_fullscreen(cx);
        if self.pending_link.is_none() {
            self.leave_player(cx);
        }
        if self.pending_link.is_some() {
            if self.desktop.is_none() {
                self.start_desktop(cx)
            } else {
                self.dispatch_app_link(cx);
            }
        }
    }
    fn dispatch_app_link(&mut self, cx: &mut Context<Self>) -> bool {
        if self.commands.is_some() || self.desktop.as_ref().and_then(|a| a.data.as_ref()).is_none() {
            return false;
        }
        let Some(link) = self.pending_link.take() else {
            return false;
        };
        match link {
            AppDeepLink::Downloads => self.open_downloads(cx),
            AppDeepLink::Meta { media_type, id } => self.open_details(media_type, id, cx),
            AppDeepLink::AddonInstall { manifest_url } => self.prefill_manifest(manifest_url, cx),
            AppDeepLink::Party { code } => self.open_party_invite(code, cx),
        }
        cx.notify();
        true
    }
}
