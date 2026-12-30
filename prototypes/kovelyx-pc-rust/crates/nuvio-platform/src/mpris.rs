//! Linux desktop media keys and Now Playing. Expose the same four transport
//! commands as the Compose player, only while the host owns a live session.
//! GIO dispatches commands on GTK's main context; publishing from the mpv
//! event thread does not block on a D-Bus round trip.

use gtk::gio::prelude::CancellableExt;
use gtk::{
    gio,
    glib::{
        self, Variant,
        variant::{ObjectPath, ToVariant},
    },
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const API: &str = include_str!("mpris.xml");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Play,
    Pause,
    PlayPause,
    Stop,
}

pub struct Player(Arc<Session>);

struct Session {
    command: Box<dyn Fn(Command) + Send + Sync>,
    playback: Mutex<Playback>,
    cancel: gio::Cancellable,
    export: Mutex<Option<Export>>,
}

#[derive(Default)]
struct Playback {
    playing: bool,
    metadata: Metadata,
}

#[derive(Default, Eq, PartialEq)]
struct Metadata {
    title: String,
    subtitle: String,
    artwork: String,
}

impl Player {
    pub fn start(on_command: impl Fn(Command) + Send + Sync + 'static) -> Self {
        let cancel = gio::Cancellable::new();
        let session = Arc::new(Session {
            command: Box::new(on_command),
            playback: Mutex::default(),
            cancel: cancel.clone(),
            export: Mutex::default(),
        });
        let weak = Arc::downgrade(&session);
        glib::MainContext::default().spawn(async move {
            let Ok(Some(bus)) = gio::spawn_blocking(move || crate::linux::session_bus(&cancel)).await else {
                return;
            };
            let Some(current) = weak.upgrade() else { return };
            match Export::register(bus, &weak) {
                Ok(export) => *current.export.lock().unwrap_or_else(PoisonError::into_inner) = Some(export),
                Err(error) => log::debug!("Cannot export MPRIS controls: {error}"),
            }
        });
        Self(session)
    }

    pub fn set_playing(&self, playing: bool) {
        let mut state = self.0.playback.lock().unwrap_or_else(PoisonError::into_inner);
        if state.playing != playing {
            state.playing = playing;
            self.0.publish("PlaybackStatus", &state);
        }
    }

    pub fn set_metadata(&self, title: &str, subtitle: &str, artwork_url: &str) {
        let metadata = Metadata::new(title, subtitle, artwork_url);
        let mut state = self.0.playback.lock().unwrap_or_else(PoisonError::into_inner);
        if state.metadata != metadata {
            state.metadata = metadata;
            self.0.publish("Metadata", &state);
        }
    }
}

impl Metadata {
    fn new(title: &str, subtitle: &str, artwork_url: &str) -> Self {
        // Session-bus metadata is readable by other apps and can appear on the
        // lock screen. Never publish stream URLs, local files or signed artwork.
        let text = |s: &str| {
            let s = s.trim();
            if s.contains("://") || s.starts_with('/') || s.starts_with("magnet:") || s.starts_with("file:") {
                String::new()
            } else {
                s.replace('\0', "")
            }
        };
        let artwork = if artwork_url.starts_with("https://image.tmdb.org/t/p/")
            && !artwork_url.contains(['?', '#', '\0'])
        {
            artwork_url.to_owned()
        } else {
            String::new()
        };
        Self {
            title: text(title),
            subtitle: text(subtitle),
            artwork,
        }
    }

    fn variant(&self) -> Variant {
        let track = ObjectPath::try_from("/com/nuvio/app/CurrentTrack").expect("static object path");
        let mut entries = BTreeMap::from([("mpris:trackid", track.to_variant())]);
        for (key, value) in [
            ("xesam:title", &self.title),
            ("xesam:album", &self.subtitle),
            ("mpris:artUrl", &self.artwork),
        ] {
            if !value.is_empty() {
                entries.insert(key, value.to_variant());
            }
        }
        entries.to_variant()
    }
}

fn desktop_entry(flatpak_id: Option<&str>) -> &'static str {
    match flatpak_id {
        Some("com.nuvio.desktoprs") => "com.nuvio.desktoprs",
        _ => "Kovelyx-Essai",
    }
}

impl Playback {
    fn property(&self, name: &str) -> Variant {
        match name {
            "Identity" => "Kovelyx-Essai".to_variant(),
            "DesktopEntry" => desktop_entry(std::env::var("FLATPAK_ID").as_deref().ok()).to_variant(),
            "SupportedUriSchemes" | "SupportedMimeTypes" => Vec::<String>::new().to_variant(),
            "PlaybackStatus" => if self.playing { "Playing" } else { "Paused" }.to_variant(),
            "Rate" | "MinimumRate" | "MaximumRate" | "Volume" => 1.0_f64.to_variant(),
            "Position" => 0_i64.to_variant(),
            "Metadata" => self.metadata.variant(),
            "CanPlay" | "CanPause" | "CanControl" => true.to_variant(),
            _ => false.to_variant(),
        }
    }
}

impl Session {
    fn publish(&self, name: &str, state: &Playback) {
        let export = self.export.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(service) = export.as_ref() else { return };
        let changed = BTreeMap::from([(name, state.property(name))]);
        let args = (PLAYER, changed, Vec::<String>::new()).to_variant();
        let _ = service.bus.emit_signal(
            None,
            PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&args),
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(export) = self
            .export
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            // Unregister the local closures on their originating context.
            glib::idle_add_once(move || drop(export));
        }
    }
}

struct Export {
    bus: gio::DBusConnection,
    registrations: Vec<gio::RegistrationId>,
    owner: Option<gio::OwnerId>,
}

impl Export {
    fn register(bus: gio::DBusConnection, session: &Weak<Session>) -> Result<Self, glib::Error> {
        let mut service = Self {
            bus,
            registrations: Vec::new(),
            owner: None,
        };
        let node = gio::DBusNodeInfo::for_xml(API)?;
        for interface in node.interfaces() {
            let read = session.clone();
            let control = session.clone();
            let id = service
                .bus
                .register_object(PATH, interface)
                .property(move |_, _, _, _, name| match read.upgrade() {
                    Some(session) => session
                        .playback
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .property(name),
                    None => Playback::default().property(name),
                })
                .method_call(move |_, _, _, _, method, _, reply| {
                    let command = match method {
                        "Play" => Command::Play,
                        "Pause" => Command::Pause,
                        "PlayPause" => Command::PlayPause,
                        "Stop" => Command::Stop,
                        _ => {
                            reply.return_dbus_error(
                                "org.freedesktop.DBus.Error.NotSupported",
                                "Unsupported transport operation",
                            );
                            return;
                        }
                    };
                    reply.return_value(None);
                    if let Some(session) = control.upgrade() {
                        (session.command)(command);
                    }
                })
                .build()?;
            service.registrations.push(id);
        }
        let name = format!("org.mpris.MediaPlayer2.nuvio_rs.instance{}", std::process::id());
        service.owner = Some(gio::bus_own_name_on_connection(
            &service.bus,
            &name,
            gio::BusNameOwnerFlags::NONE,
            |_, _| {},
            |_, _| {},
        ));
        Ok(service)
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        for id in self.registrations.drain(..) {
            let _ = self.bus.unregister_object(id);
        }
        if let Some(owner) = self.owner.take() {
            gio::bus_unown_name(owner);
        }
        self.bus.close(gio::Cancellable::NONE, |_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_match_the_desktop_player_contract() {
        let node = gio::DBusNodeInfo::for_xml(API).unwrap();
        assert_eq!(node.interfaces().len(), 2);
        let state = Playback::default();
        for (name, signature) in [
            ("Metadata", "a{sv}"),
            ("PlaybackStatus", "s"),
            ("Position", "x"),
            ("SupportedUriSchemes", "as"),
            ("Rate", "d"),
            ("CanControl", "b"),
        ] {
            assert_eq!(state.property(name).type_().as_str(), signature);
        }
        assert_eq!(state.property("PlaybackStatus").str(), Some("Paused"));
        assert_eq!(state.property("Identity").str(), Some("Kovelyx-Essai"));
        assert_eq!(desktop_entry(None), "Kovelyx-Essai");
        assert_eq!(desktop_entry(Some("com.nuvio.desktoprs")), "com.nuvio.desktoprs");
        assert_eq!(desktop_entry(Some("org.unrelated.App")), "Kovelyx-Essai");
        assert_eq!(state.property("CanPlay").get::<bool>(), Some(true));
        assert_eq!(state.property("CanSeek").get::<bool>(), Some(false));
    }

    #[test]
    fn metadata_does_not_expose_signed_urls_or_file_paths() {
        let metadata = Metadata::new(
            "Film\0",
            "/home/name/file.mkv",
            "https://image.tmdb.org/t/p/original/x?token=secret",
        );
        let values = metadata.variant().get::<BTreeMap<String, Variant>>().unwrap();
        assert_eq!(values["mpris:trackid"].type_().as_str(), "o");
        assert_eq!(values["xesam:title"].str(), Some("Film"));
        assert!(!values.contains_key("mpris:artUrl"));
        assert!(!values.contains_key("xesam:album"));
    }
}
