//! Opening and leaving the account's profiles. A locked one opens with its PIN only
//! (`Accounts::verify_pin`).
use super::*;
pub(super) fn signed_out() -> String {
    nuvio_core::ui_text::marker("auth_notice_signed_out")
}

impl Player {
    pub(super) fn profile_pin_digit(&mut self, digit: char, cx: &mut Context<Self>) {
        let a = self.app();
        let (Some(index), Page::Profiles(state)) = (a.selected_profile, &a.page) else {
            return;
        };
        if a.loading || !digit.is_ascii_digit() || a.fields.pin.len() >= 4 {
            return;
        }
        let Some(profile) = state
            .profiles
            .iter()
            .find(|p| p.profile_index == index && p.pin_enabled)
        else {
            return;
        };
        let name = profile.name.clone();
        a.fields.pin.push(digit);
        a.notice = None;
        cx.notify();
        if a.fields.pin.len() < 4 {
            return;
        }
        let pin = a.fields.pin.clone();
        let Some(account) = self.cloud() else { return };
        let check = async move {
            account
                .verify_pin(index, &pin)
                .await
                .map_err(|why| why.to_string())
        };
        self.job(check, cx, move |v, answer, cx| {
            if v.app().selected_profile != Some(index) {
                return; // The dialog was closed before the answer.
            }
            if answer.unlocked {
                return v.enter_profile(index, name, true, cx);
            }
            let why = profile_editor::pin_error(answer.message.as_deref(), answer.retry_after_seconds, cx);
            let a = v.app();
            a.fields.pin.clear();
            a.notice = Some(why);
        });
    }

    /// The profile stays locked.
    pub(super) fn close_profile_pin(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        a.selected_profile = None;
        a.fields.pin.clear();
        a.fields.focus = None;
        a.notice = None;
        cx.notify()
    }
    pub(super) fn erase_profile_pin(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        if !a.loading {
            a.fields.pin.pop();
            cx.notify()
        }
    }
    pub(super) fn profile_gate(&mut self, s: ProfileState, cx: &mut Context<Self>) {
        let auto = self.app().auto_profile;
        let host = self.app().host.clone();
        self.app().download_queue = Default::default();
        self.app().home = Default::default();
        self.app().discovery = Default::default();
        self.reset_party();
        self.app().home_collections = Arc::default();
        self.app().details = Default::default();
        let mut clean = Desktop::new();
        if matches!(self.app().page, Page::Starting) {
            clean.artwork = std::mem::take(&mut self.app().artwork);
        } else {
            self.app().artwork.clear(cx);
        }
        let target = if !auto {
            None
        } else if s.remember_last_profile_enabled && s.has_ever_selected_profile {
            s.profiles
                .iter()
                .find(|p| p.profile_index == s.active_profile_index)
        } else if s.profiles.len() == 1 && !s.profiles[0].pin_enabled {
            s.profiles.first()
        } else {
            None
        };
        let target = target.map(|p| (p.profile_index, p.name.clone(), p.pin_enabled));
        if auto
            && target.is_none()
            && let Some(host) = host.clone()
        {
            clean.preload = services::home::Preload::start(host, &s, rt());
        }
        clean.host = host;
        clean.looks = std::mem::take(&mut self.app().looks);
        clean.auto_profile = auto;
        clean.navigate(Page::Profiles(s), false);
        self.desktop = Some(clean);
        self.read_looks(cx);
        if let Some((idx, name, locked)) = target {
            self.enter_profile(idx, name, locked, cx)
        }
        cx.notify()
    }
    /// Closes everything of the account that is open, and says when its last changes are sent.
    fn leave_session(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl Future<Output = ()> + Send + 'static + use<>> {
        self.stop(cx);
        let host = self.app().host.clone();
        self.app().download_queue = Default::default();
        self.app().home = Default::default();
        self.app().discovery = Default::default();
        self.reset_party();
        self.app().home_collections = Arc::default();
        self.app().details = Default::default();
        self.app().artwork.clear(cx);
        let last = self.app().last_send();
        // Immediately stop showing private metadata. The account service revokes scoped database
        // handles on sign-out, even if sending the remote logout subsequently fails.
        self.desktop = Some(Desktop::new());
        self.app().host = host;
        last
    }
    pub(super) fn signout(&mut self, cx: &mut Context<Self>) {
        let Some(Host::Cloud(account, servers)) = self.app().host.clone() else {
            return;
        };
        let last = self.leave_session(cx);
        self.job(
            async move {
                if let Some(last) = last {
                    last.await;
                }
                // Signed out here even when the service does not answer.
                let _ = account.sign_out().await;
                if account.current_user().await.is_some() {
                    return Err("Could not sign out. Retry startup.".into());
                }
                services::backend::clean_up(&account, &servers).await;
                Ok(())
            },
            cx,
            |v, (), cx| {
                v.app().navigate(Page::Auth, false);
                cx.notify()
            },
        )
    }

    /// `resetAfterLostSession`: the account service does not accept the session anymore.
    pub(super) fn session_lost(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.app().host.clone() else {
            return;
        };
        let last = self.leave_session(cx);
        self.job(
            async move {
                if let Some(last) = last {
                    last.await;
                }
                Ok(host.lost_session().await)
            },
            cx,
            |v, lost, cx| {
                let a = v.app();
                a.navigate(Page::Auth, false);
                a.notice = lost.then(signed_out);
                cx.notify()
            },
        )
    }
}
