//! Native opt-in Discord presence: a public catalog playback category or an explicit clear.
use super::*;
use nuvio_discord::{DiscordActivity, DiscordPresenceManager};
use nuvio_trackers::WatchProgressPlaybackSession;

const GPUI_PRESENCE: &str = "gpui_discord_rich_presence";

pub(super) fn allowed(data: &Data) -> Result<bool> {
    Ok(data
        .db
        .get_setting(&nuvio_storage::profile_setting_key(GPUI_PRESENCE, data.profile))
        .map_err(|_| "Could not read the Discord preference.")?
        .as_deref()
        == Some("true"))
}
pub(super) fn set_allowed(data: &Data, enabled: bool) -> Result<bool> {
    data.db
        .set_setting(
            &nuvio_storage::profile_setting_key(GPUI_PRESENCE, data.profile),
            if enabled { "true" } else { "false" },
        )
        .map_err(|_| "Could not save the Discord preference.")?;
    Ok(enabled)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PublicPlayback {
    Movie,
    Series,
}

fn public_playback(session: &WatchProgressPlaybackSession) -> Option<PublicPlayback> {
    if nuvio_core::library::is_server_item_id(Some(&session.parent_meta_id)) {
        return None;
    }
    let public_id = |id: &str| {
        id.strip_prefix("tt").is_some_and(|digits| {
            (7..=12).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
        })
    };
    if !session.imdb_id.as_deref().is_some_and(public_id) && !public_id(&session.parent_meta_id) {
        return None;
    }
    match session.content_type.as_str() {
        "movie" => Some(PublicPlayback::Movie),
        "series" | "tv" | "anime" => Some(PublicPlayback::Series),
        _ => None,
    }
}

impl PublicPlayback {
    fn rpc(self) -> DiscordActivity {
        DiscordActivity {
            activity_type: 3, // Watching, same as the shared desktop mapping.
            details: Some(
                match self {
                    Self::Movie => "Watching a movie",
                    Self::Series => "Watching a series",
                }
                .into(),
            ),
            ..Default::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Presence {
    manager: Option<DiscordPresenceManager>,
    eligible: Option<PublicPlayback>,
    visible: Option<PublicPlayback>,
    #[cfg(test)]
    injected: Option<Box<dyn FnMut(Option<DiscordActivity>)>>,
}
impl Presence {
    pub(super) fn begin(&mut self, consented: bool, session: &WatchProgressPlaybackSession) {
        self.end();
        self.eligible = consented.then(|| public_playback(session)).flatten();
    }
    pub(super) fn observe(
        &mut self,
        snapshot: &nuvio_core::PlayerPlaybackSnapshot,
        real_frame: bool,
        closing: bool,
    ) {
        if closing || snapshot.ended {
            self.end();
        } else {
            let ready = real_frame && !snapshot.paused && !snapshot.loading;
            self.publish(ready.then_some(self.eligible).flatten());
        }
    }
    pub(super) fn end(&mut self) {
        self.eligible = None;
        self.publish(None);
    }
    fn publish(&mut self, next: Option<PublicPlayback>) {
        if next == self.visible {
            return;
        }
        self.visible = next;
        let activity = next.map(PublicPlayback::rpc);
        #[cfg(test)]
        if let Some(sink) = self.injected.as_mut() {
            sink(activity);
            return;
        }
        if activity.is_some() && self.manager.is_none() {
            self.manager = Some(DiscordPresenceManager::new_explicit());
        }
        if let Some(manager) = &self.manager {
            manager.publish_explicit(activity);
        }
    }
    pub(super) fn release(&mut self) -> Option<DiscordPresenceManager> {
        self.end();
        self.manager.take()
    }
}
impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(manager) = self.release() {
            // Profile change/sign-out must not wait on a stalled local pipe on the UI thread.
            let _ = std::thread::Builder::new()
                .name("nuvio-discord-teardown".into())
                .spawn(move || manager.shutdown());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn native_presence_requires_consent_and_real_public_playback_and_clears() {
        let captured = Rc::new(RefCell::new(Vec::new()));
        let target = captured.clone();
        let mut presence = Presence::default();
        presence.injected = Some(Box::new(move |activity| target.borrow_mut().push(activity)));
        let session = WatchProgressPlaybackSession {
            parent_meta_id: "tt1234567".into(),
            video_id: "http://secret.invalid/private token".into(),
            content_type: "movie".into(),
            title: "Private user title".into(),
            ..Default::default()
        };
        let mut playing = nuvio_core::PlayerPlaybackSnapshot {
            paused: false,
            loading: false,
            ..Default::default()
        };
        presence.begin(false, &session);
        presence.observe(&playing, true, false);
        assert!(captured.borrow().is_empty());
        presence.begin(true, &session);
        presence.observe(&playing, false, false);
        assert!(captured.borrow().is_empty());
        presence.observe(&playing, true, false);
        presence.observe(&playing, true, false);
        playing.paused = true;
        presence.observe(&playing, true, false);
        playing.paused = false;
        presence.observe(&playing, true, false);
        presence.observe(&playing, true, true);
        presence.observe(&playing, true, false); // late player update after stop
        let server = WatchProgressPlaybackSession {
            parent_meta_id: "srv1:private".into(),
            imdb_id: Some("tt1234567".into()),
            ..session.clone()
        };
        presence.begin(true, &server);
        presence.observe(&playing, true, false);
        let events = captured.borrow();
        assert_eq!(
            events
                .iter()
                .map(|event| event.as_ref().and_then(|e| e.details.as_deref()))
                .collect::<Vec<_>>(),
            [Some("Watching a movie"), None, Some("Watching a movie"), None]
        );
        let raw = serde_json::to_string(&*events).unwrap();
        for omitted in [
            "tt1234567",
            "secret.invalid",
            "Private user title",
            "timestamp",
            "assets",
        ] {
            assert!(!raw.contains(omitted), "{raw}");
        }
    }

    #[test]
    fn native_discord_consent_is_opt_in_and_profile_local() {
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        db.set_setting("discord_rich_presence_enabled", "true").unwrap(); // unrelated legacy/global setting
        let data = crate::services::library::test_profile_data(db.clone(), 1).unwrap();
        let other = crate::services::library::test_profile_data(db, 2).unwrap();
        assert!(!allowed(&data).unwrap());
        assert!(set_allowed(&data, true).unwrap());
        assert!(allowed(&data).unwrap());
        assert!(!allowed(&other).unwrap());
        assert!(!set_allowed(&data, false).unwrap());
        assert!(!allowed(&data).unwrap());
    }
}
