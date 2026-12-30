//! Settings → Playback (`Playback*Page.svelte`).
use super::controls::{Dialog, Pick, Row, Slider, TextQuestion, fill, note, one_of, say, section, words};
use super::*;
use crate::{
    locale_format::Arg,
    services::{
        external_player::{self as other, App},
        setting_values::Write,
        stream_policy::Settings as StreamChoice,
        subtitle_fonts,
    },
};
use nuvio_core::{
    stream_auto_play::{self as auto_play, keys},
    subtitle_style as style,
};
use nuvio_engines::p2p::{P2pCacheSize, P2pSettings, P2pTorrentProfile};
use nuvio_player::{
    autosync::Preferences as AutoSync,
    languages::{audio_option, subtitle_option},
    skip_intro::{AutoSkipSegmentType as Segment, SkipSegmentsSettings},
};
use std::rc::Rc;

const REMEMBER_DELAY: &str = "remember_audio_delay_per_device";
const DOWNMIX: &str = "downmix_enabled";
const DOWNMIX_CHANNELS: &str = "audio_output_channels";
const DOWNMIX_VOLUME: &str = "maintain_original_audio_on_downmix";
pub(super) const P2P: &str = "p2p_enabled";
const HIDE_TORRENT_STATS: &str = "hide_torrent_stats";
const TORRENT_PROFILE: &str = "torrent_profile";
const TORRENT_CACHE: &str = "cache_size";
/// `audiosync.rs`.
const SPEECH_FALLBACK: &str = "audio_sync_fallback_enabled";
const SPEECH_SAMPLING: &str = "audio_sync_sampling_mode";

pub(super) const KEYS: &[&str] = &[
    service::LOADING_OVERLAY,
    service::LOADING_STATUS,
    service::PAUSE_OVERLAY,
    service::CONTENT_WARNINGS,
    service::CHAPTERS,
    service::CHAPTER_TITLE,
    service::HOLD_ENABLED,
    service::HOLD_VALUE,
    service::DECODER,
    service::RTX_SUPER_RESOLUTION,
    service::RTX_HDR,
    service::AUDIO,
    service::AUDIO_SECONDARY,
    REMEMBER_DELAY,
    DOWNMIX,
    DOWNMIX_CHANNELS,
    DOWNMIX_VOLUME,
    service::SUBTITLE,
    service::SUBTITLE_SECONDARY,
    service::SUBTITLE_STRIP_SDH,
    service::SUBTITLE_USE_FORCED,
    service::SUBTITLE_SHOW_PREFERRED,
    AutoSync::ENABLED_KEY,
    AutoSync::AGGRESSIVE_KEY,
    AutoSync::TOLERANCE_KEY,
    SPEECH_FALLBACK,
    SPEECH_SAMPLING,
    service::SKIP_INTRO,
    service::AUTO_SKIP,
    service::AUTO_SKIP_CREDITS,
    service::ANIME_SKIP,
    service::ANIME_SKIP_CLIENT,
    service::SUBMIT_SEGMENTS,
    service::INTRODB_KEY,
    service::UP_NEXT_AUTO,
    service::UP_NEXT_FALLBACK,
    service::STILL_WATCHING,
    service::STILL_WATCHING_THRESHOLD,
    service::UP_NEXT_PRELOAD,
    service::UP_NEXT_MODE,
    service::UP_NEXT_PERCENT,
    service::UP_NEXT_MINUTES,
    keys::REUSE_LAST_LINK_ENABLED,
    keys::REUSE_LAST_LINK_CACHE_HOURS,
    keys::MODE,
    keys::SOURCE,
    keys::SELECTED_ADDONS,
    keys::SELECTED_PLUGINS,
    keys::REGEX,
    keys::TIMEOUT_SECONDS,
    keys::FALLBACK_ON_FAILURE,
    keys::FALLBACK_MAX_SOURCES,
    keys::FALLBACK_STARTUP_TIMEOUT_SECONDS,
    keys::PREFER_BINGE_GROUP,
    keys::REUSE_BINGE_GROUP,
    P2P,
    "enable_upload",
    "p2p_enable_upload",
    HIDE_TORRENT_STATS,
    "p2p_hide_torrent_stats",
    TORRENT_PROFILE,
    "p2p_torrent_profile",
    TORRENT_CACHE,
    "p2p_cache_size",
    other::ENABLED,
    other::SELECTED,
    other::FORWARD_SUBTITLES,
    menus::RECENT_SEARCHES,
    captions::LIBASS,
    captions::ENGINE,
    style::TEXT_COLOR_KEY,
    style::APPEARANCE_KEY,
    style::BACKGROUND_COLOR_KEY,
    style::OUTLINE_COLOR_KEY,
    style::OUTLINE_ENABLED_KEY,
    style::OUTLINE_WIDTH_KEY,
    style::BOLD_KEY,
    style::FONT_SIZE_SP_KEY,
    style::BOTTOM_OFFSET_KEY,
];

/// What the pages offer to choose from, apart from what is saved.
#[derive(Default)]
pub(super) struct Lists {
    /// Addons and plugins that serve streams, by name.
    addons: Vec<String>,
    plugins: Vec<String>,
    pub(super) fonts: Vec<subtitle_fonts::Font>,
    /// Fonts the text system does not know yet.
    unseen: Vec<subtitle_fonts::Unseen>,
    pub(super) players: Vec<App>,
    /// What recognises speech, to align subtitles to it.
    pub(super) speech: nuvio_gpui_tracking::SpeechModelState,
}
impl Lists {
    fn read(data: &Data) -> Result<Self> {
        use nuvio_engines::usenet::streams::BUILT_IN_USENET_GROUP_NAME;
        let mut addons: Vec<_> = data
            .addon_list()?
            .into_iter()
            .filter(|addon| addon.enabled)
            .filter(|addon| {
                let resources = addon.manifest.iter().flat_map(|manifest| &manifest.resources);
                resources.into_iter().any(|resource| resource.name == "stream")
            })
            // Its sources are listed under this name too.
            .map(|addon| addon.display_title())
            .collect();
        // Built-in Usenet can be allowed like an addon.
        if data.usenet_streams() {
            addons.push(BUILT_IN_USENET_GROUP_NAME.into());
        }
        let mut plugins = data.enabled_plugin_names();
        for names in [&mut addons, &mut plugins] {
            names.sort();
            names.dedup();
        }
        Ok(Self {
            addons,
            plugins,
            fonts: subtitle_fonts::installed(),
            unseen: subtitle_fonts::unseen(),
            players: data.external_players(),
            speech: data.tracking().speech_model(),
        })
    }
}

impl Player {
    /// The speech model changed.
    pub(in crate::desktop) fn show_speech_model(&mut self) {
        if let Some(a) = self.desktop.as_mut()
            && let Some(data) = &a.data
        {
            a.native_settings.lists.speech = data.tracking().speech_model();
        }
    }
}

pub(super) fn is(page: &str) -> bool {
    matches!(
        page,
        "Player"
            | "Player interface"
            | "Video"
            | "Audio"
            | "Subtitles"
            | "Up Next"
            | "Skip segments"
            | "Stream selection"
            | "P2P streaming"
    )
}

pub(super) fn load(view: &mut Player, cx: &mut Context<Player>) {
    view.load_setting_values(
        |data| Ok((data.setting_values(KEYS)?, Lists::read(data)?)),
        |v, mut lists, cx| {
            subtitle_fonts::show(std::mem::take(&mut lists.unseen), cx);
            v.app().native_settings.lists = lists;
        },
        cx,
    );
}

/// The settings of these pages, once they are read.
pub(super) fn read(a: &Desktop) -> Option<&Values> {
    a.setting_values().filter(|values| values.has(KEYS))
}

pub(super) fn screen(page: &str, p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(values) = read(a) else { return p };
    let outside = outside::preference(values, &a.native_settings.lists);
    let sheet = Sheet {
        values,
        a,
        cx,
        here: !outside.on,
        subtitles: !outside.on || outside.subtitles,
    };
    match page {
        "Player" => p.child(outside::screen(&sheet)),
        "Player interface" => p.child(sheet.interface()),
        "Video" => p.children(sheet.video()),
        "Audio" => p.children(sheet.audio()),
        "Subtitles" => p.child(sheet.subtitles()).child(captions::rendering(&sheet)),
        "Up Next" => p.child(sheet.up_next()),
        "Skip segments" => p.child(sheet.skip()),
        "Stream selection" => p.children(sheet.streams()),
        "P2P streaming" => p.child(sheet.p2p()),
        _ => p,
    }
}

/// `PlaybackSettingsRoot`.
pub(super) fn root(a: &Desktop, cx: &Context<Player>) -> Div {
    let routes = [
        ("Player", "player"),
        ("Stream selection", "stream_selection"),
        ("Up Next", "up_next"),
        ("Skip segments", "skip"),
        ("Player interface", "interface"),
        ("Audio", "audio"),
        ("Subtitles", "subtitles"),
        ("Video", "video"),
        ("P2P streaming", "p2p"),
    ];
    let row = |(route, key): (&'static str, &str)| {
        let title = say(cx, &format!("settings_playback_page_{key}"));
        let about = say(cx, &format!("settings_playback_page_{key}_description"));
        Row::open(route, title, about, move |v, cx| v.open_setting(route, cx))
    };
    controls::card(routes.map(row).into(), a, cx)
}

/// One of the pages, while it is drawn.
pub(super) struct Sheet<'a, 'b> {
    pub(super) values: &'a Values,
    pub(super) a: &'a Desktop,
    pub(super) cx: &'a Context<'b, Player>,
    /// Streams play in Nuvio. What only its own player does cannot be changed otherwise.
    pub(super) here: bool,
    /// Which subtitles are wanted matters, here or in the other player.
    subtitles: bool,
}
/// What may be chosen besides the languages: its code, its name and what is said about it.
type Special = (Option<&'static str>, &'static str, &'static str);
const NO_LANGUAGE: Special = (None, "settings_playback_option_none", "");

impl Sheet<'_, '_> {
    fn about(&self, key: &str) -> &'static str {
        if key.is_empty() { "" } else { say(self.cx, key) }
    }
    /// A switch over a saved flag.
    pub(super) fn switch(&self, key: &'static str, title: &str, about: &str, unset: bool) -> Row {
        let on = self.values.flag(key, unset);
        let title = say(self.cx, title);
        Row::switch(key, title, self.about(about), on, move |on, v, cx| {
            v.save_settings(vec![(key, Some(on.to_string()))], cx)
        })
    }
    /// A slider over a saved number.
    fn slider(
        &self,
        key: &'static str,
        title: &str,
        about: &str,
        (value, range, step): (f32, std::ops::RangeInclusive<f32>, f32),
        shown: impl Fn(f32, &gpui::App) -> String + 'static,
    ) -> Row {
        let save = move |value: f32, v: &mut Player, cx: &mut Context<Player>| {
            v.save_settings(vec![(key, Some(value.to_string()))], cx);
        };
        let slider = Slider::new(value, range, step, shown, save);
        Row::slider(key, say(self.cx, title), self.about(about), slider)
    }
    /// A row that opens a list to choose one from. `about` gives the text under an option.
    fn choose<T: PartialEq + Copy + 'static>(
        &self,
        key: &'static str,
        title: &str,
        current: T,
        options: &'static [(T, &'static str)],
        about: fn(&str) -> Option<String>,
        stored: fn(T) -> String,
    ) -> Row {
        let title = say(self.cx, title);
        let shown = options.iter().find(|(value, _)| *value == current);
        let shown = shown.map_or("", |(_, name)| say(self.cx, name));
        Row::open(key, title, shown, move |v, cx| {
            let show = move |_: &Desktop, cx: &Context<Player>| {
                let pick = |(value, name): &(T, &'static str)| {
                    let about = about(name).map_or("", |key| say(cx, &key));
                    saves(say(cx, name), *value == current, key, stored(*value)).about(about)
                };
                one_of(title, options.iter().map(pick).collect())
            };
            v.ask_setting(show, cx);
        })
    }
    pub(super) fn section(&self, title: &str, rows: Vec<Row>) -> Div {
        section(say(self.cx, title), rows, self.a, self.cx)
    }

    fn interface(&self) -> Div {
        let defaults = service::PlaybackInterface::default();
        let hold = self
            .values
            .flag(service::HOLD_ENABLED, defaults.hold_speed_enabled);
        let speed = self.values.parsed(service::HOLD_VALUE);
        let speed: f32 = speed.unwrap_or(defaults.hold_speed);
        let mut rows = vec![
            self.switch(
                service::LOADING_OVERLAY,
                "settings_playback_show_loading_overlay",
                "settings_playback_show_loading_overlay_description",
                defaults.loading_overlay,
            ),
            self.switch(
                service::LOADING_STATUS,
                "playback_show_loading_status",
                "playback_show_loading_status_sub",
                defaults.loading_status,
            ),
            self.switch(
                service::PAUSE_OVERLAY,
                "settings_playback_pause_overlay",
                "settings_playback_pause_overlay_description",
                defaults.pause_overlay,
            ),
            self.switch(
                service::CONTENT_WARNINGS,
                "settings_playback_parental_guide",
                "settings_playback_parental_guide_description",
                defaults.content_warnings,
            ),
            self.switch(
                service::HOLD_ENABLED,
                "settings_playback_hold_to_speed",
                "settings_playback_hold_to_speed_description",
                defaults.hold_speed_enabled,
            )
            .enabled(self.here),
        ];
        if hold && self.here {
            let title = say(self.cx, "settings_playback_hold_speed");
            let ask = move |v: &mut Player, cx: &mut Context<Player>| {
                let pick = move |value: f32| {
                    let key = service::HOLD_VALUE;
                    saves(format!("{value}x"), speed == value, key, value.to_string())
                };
                v.ask_setting(
                    move |_, _| one_of(title, service::HOLD_SPEED_OPTIONS.map(pick).into()),
                    cx,
                );
            };
            rows.push(Row::open(service::HOLD_VALUE, title, format!("{speed}x"), ask));
        }
        let chapters = self.switch(
            service::CHAPTERS,
            "settings_playback_exo_chapters",
            "settings_playback_chapters_description",
            true,
        );
        rows.push(chapters.enabled(self.here));
        let title = self.switch(
            service::CHAPTER_TITLE,
            "settings_playback_chapter_title",
            "settings_playback_chapter_title_description",
            defaults.chapter_title,
        );
        rows.push(title.enabled(self.here && self.values.flag(service::CHAPTERS, true)));
        self.section("settings_playback_page_interface", rows)
    }

    fn decoder(&self) -> DecoderPriority {
        self.values
            .parsed(service::DECODER)
            .map(DecoderPriority::from_i32)
            .unwrap_or_default()
    }
    fn video(&self) -> Vec<Div> {
        const OPTIONS: [(DecoderPriority, &str); 3] = [
            (
                DecoderPriority::HardwareOnly,
                "settings_playback_decoder_device_only",
            ),
            (DecoderPriority::Auto, "settings_playback_decoder_prefer_device"),
            (DecoderPriority::Software, "settings_playback_decoder_prefer_app"),
        ];
        let title = "settings_playback_decoder_priority";
        let stored = |decoder: DecoderPriority| decoder.as_i32().to_string();
        let row = self.choose(
            service::DECODER,
            title,
            self.decoder(),
            &OPTIONS,
            |_| None,
            stored,
        );
        let mut sections = vec![self.section("settings_playback_section_decoder", vec![row.enabled(self.here)])];
        if cfg!(windows) {
            let rows = vec![
                self.switch(
                    service::RTX_SUPER_RESOLUTION,
                    "settings_playback_nvidia_rtx_super_resolution",
                    "settings_playback_nvidia_rtx_super_resolution_desc",
                    false,
                ),
                self.switch(
                    service::RTX_HDR,
                    "settings_playback_nvidia_rtx_hdr",
                    "settings_playback_nvidia_rtx_hdr_desc",
                    false,
                ),
            ];
            sections.push(self.section("settings_playback_nvidia_rtx_video_section", rows));
        }
        sections
    }

    fn audio(&self) -> [Div; 2] {
        const ORIGINAL: Special = (
            Some(audio_option::ORIGINAL),
            "settings_playback_option_original",
            "settings_playback_option_original_hint",
        );
        const FILE: Special = (
            Some(audio_option::DEFAULT),
            "settings_playback_option_default",
            "",
        );
        const DEVICE: Special = (
            Some(audio_option::DEVICE),
            "settings_playback_option_device_language",
            "",
        );
        const CHANNELS: [&str; 10] = [
            "2.0", "2.1", "3.0", "3.1", "4.0", "4.1", "5.0", "5.1", "7.0", "7.1",
        ];
        let read = |key| {
            self.values
                .raw(key)
                .and_then(|code| service::audio_language(&code))
        };
        let preferred = read(service::AUDIO).unwrap_or_else(|| audio_option::DEVICE.into());
        let languages = [
            self.language(
                service::AUDIO,
                "settings_playback_preferred_audio_language",
                Some(preferred),
                &[FILE, DEVICE, ORIGINAL],
                "generic_unknown",
            ),
            self.language(
                service::AUDIO_SECONDARY,
                "settings_playback_secondary_audio_language",
                read(service::AUDIO_SECONDARY),
                &[NO_LANGUAGE, ORIGINAL],
                "generic_unknown",
            ),
            self.switch(
                REMEMBER_DELAY,
                "settings_playback_remember_audio_delay",
                "settings_playback_remember_audio_delay_description",
                true,
            ),
        ];
        // `downmixAvailable`: only with "Prefer app decoders".
        let decodes = self.decoder() == DecoderPriority::Software;
        let available = decodes && self.here;
        let on = decodes && self.values.flag(DOWNMIX, false);
        let switch = Row::switch(
            DOWNMIX,
            say(self.cx, "settings_playback_downmix"),
            say(self.cx, "settings_playback_downmix_description"),
            on,
            |on, v, cx| v.save_settings(vec![(DOWNMIX, Some(on.to_string()))], cx),
        );
        let mut downmix = vec![switch.enabled(available)];
        if on {
            let saved = self.values.text(DOWNMIX_CHANNELS);
            let current = CHANNELS.into_iter().find(|known| *known == saved.trim());
            let current = current.unwrap_or(CHANNELS[0]);
            let title = say(self.cx, "settings_playback_downmix_channels");
            let ask = move |v: &mut Player, cx: &mut Context<Player>| {
                let pick = move |value: &'static str| {
                    saves(value, value == current, DOWNMIX_CHANNELS, value.to_owned())
                };
                v.ask_setting(move |_, _| one_of(title, CHANNELS.map(pick).into()), cx);
            };
            downmix.push(Row::open(DOWNMIX_CHANNELS, title, current, ask).enabled(available));
            let volume = self.switch(
                DOWNMIX_VOLUME,
                "settings_playback_downmix_maintain_volume",
                "settings_playback_downmix_maintain_volume_description",
                true,
            );
            downmix.push(volume.enabled(available));
        }
        let languages = languages.map(|row| row.enabled(self.here)).into();
        [
            self.section("settings_playback_page_audio", languages),
            self.section("settings_playback_downmix_section", downmix),
        ]
    }

    /// A row that opens the languages to choose from, after the `special` ones.
    fn language(
        &self,
        key: &'static str,
        title: &str,
        current: Option<String>,
        special: &'static [Special],
        unknown: &str,
    ) -> Row {
        let title = say(self.cx, title);
        let named = special.iter().find(|(code, ..)| *code == current.as_deref());
        let named = named.map(|(_, name, _)| *name);
        let shown = named.or_else(|| language_name(current.as_deref()?));
        let shown = say(self.cx, shown.unwrap_or(unknown));
        Row::open(key, title, shown, move |v, cx| {
            let current = current.clone();
            let show = move |_: &Desktop, cx: &Context<Player>| {
                let pick = |code: Option<&'static str>, name: &str, about: &str| {
                    let chosen = match (code, current.as_deref()) {
                        (Some(code), Some(current)) => code.eq_ignore_ascii_case(current),
                        (code, current) => code == current,
                    };
                    let about = if about.is_empty() { "" } else { say(cx, about) };
                    Pick::new(say(cx, name), chosen, move |v, cx| {
                        v.choose_language(key, code, cx);
                    })
                    .about(about)
                };
                let special = special.iter().map(|(code, name, about)| pick(*code, name, about));
                let languages = LANGUAGES.iter().map(|(code, name)| pick(Some(code), name, ""));
                one_of(title, special.chain(languages).collect())
            };
            v.ask_setting(show, cx);
        })
    }

    fn subtitles(&self) -> Div {
        const FORCED: Special = (
            Some(subtitle_option::FORCED),
            "settings_playback_option_forced",
            "",
        );
        const NONE: Special = (Some(subtitle_option::NONE), NO_LANGUAGE.1, "");
        const DEVICE: Special = (
            Some(subtitle_option::DEVICE),
            "settings_playback_option_device_language",
            "",
        );
        let (preferred, secondary) = subtitle_languages(self.values);
        let prefers = prefers_a_subtitle_language(&preferred, secondary.as_deref());
        let about = if prefers {
            "settings_playback_subtitle_show_preferred_only_description"
        } else {
            "settings_playback_subtitle_show_preferred_only_needs_language"
        };
        let only_preferred = Row::switch(
            service::SUBTITLE_SHOW_PREFERRED,
            say(self.cx, "settings_playback_subtitle_show_preferred_only"),
            say(self.cx, about),
            prefers && self.values.flag(service::SUBTITLE_SHOW_PREFERRED, false),
            |on, v, cx| {
                let write = (service::SUBTITLE_SHOW_PREFERRED, Some(on.to_string()));
                v.save_settings(vec![write], cx)
            },
        );
        let mut rows = vec![
            self.language(
                service::SUBTITLE,
                "settings_playback_preferred_subtitle_language",
                Some(preferred),
                &[NONE, DEVICE, FORCED],
                "subtitle_language_unknown",
            )
            .enabled(self.subtitles),
            self.language(
                service::SUBTITLE_SECONDARY,
                "settings_playback_secondary_subtitle_language",
                secondary,
                &[NO_LANGUAGE, FORCED],
                "subtitle_language_unknown",
            )
            .enabled(self.subtitles),
        ];
        rows.extend(self.alignment());
        rows.extend([
            self.switch(
                service::SUBTITLE_STRIP_SDH,
                "settings_playback_subtitle_strip_sdh",
                "settings_playback_subtitle_strip_sdh_description",
                false,
            )
            .enabled(self.here),
            self.switch(
                service::SUBTITLE_USE_FORCED,
                "settings_playback_subtitle_use_forced",
                "settings_playback_subtitle_use_forced_description",
                true,
            )
            .enabled(self.here),
            only_preferred.enabled(prefers && self.here),
        ]);
        self.section("settings_playback_page_subtitles", rows)
    }

    /// `AutoSyncPlaybackSettingsRows` and `AudioSyncPlaybackSettings.kt`: aligning subtitles to those
    /// inside the video, and to its sound where there are none.
    fn alignment(&self) -> Vec<Row> {
        const SAMPLING: [(&str, &str); 2] = [
            ("LOW", "audio_sync_sampling_low"),
            ("HIGH", "audio_sync_sampling_high"),
        ];
        let raw = |key| self.values.raw(key);
        let saved = AutoSync::from_stored(
            raw(AutoSync::ENABLED_KEY).as_deref(),
            raw(AutoSync::AGGRESSIVE_KEY).as_deref(),
            raw(AutoSync::TOLERANCE_KEY).as_deref(),
        );
        let mut rows = vec![
            self.switch(
                AutoSync::ENABLED_KEY,
                "settings_playback_subtitle_auto_sync",
                "settings_playback_subtitle_auto_sync_description",
                true,
            )
            .enabled(self.here),
        ];
        if saved.enabled {
            let [mode, about] = if saved.aggressive {
                [
                    "settings_playback_auto_sync_mode_aggressive",
                    "settings_playback_auto_sync_mode_aggressive_description",
                ]
            } else {
                [
                    "settings_playback_auto_sync_mode_passive",
                    "settings_playback_auto_sync_mode_passive_description",
                ]
            };
            rows.push(
                self.switch(AutoSync::AGGRESSIVE_KEY, mode, about, true)
                    .enabled(self.here),
            );
            // Each press takes the next step.
            let steps = AutoSync::TOLERANCE_OPTIONS_MS;
            let at = steps
                .iter()
                .position(|step| *step == saved.tolerance_ms)
                .unwrap_or(0);
            let next = steps[(at + 1) % steps.len()];
            let shown = if saved.tolerance_ms > 0 {
                let value = Arg::Number(saved.tolerance_ms);
                fill(self.cx, "settings_playback_auto_sync_tolerance_value", &[value])
            } else {
                say(self.cx, "settings_playback_auto_sync_tolerance_off").to_owned()
            };
            let title = fill(
                self.cx,
                "settings_playback_auto_sync_tolerance",
                &[Arg::Text(&shown)],
            );
            let about = say(self.cx, "settings_playback_auto_sync_tolerance_description");
            let step = Row::open(AutoSync::TOLERANCE_KEY, title, about, move |v, cx| {
                v.save_settings(vec![(AutoSync::TOLERANCE_KEY, Some(next.to_string()))], cx);
            });
            rows.push(step.enabled(self.here));
        }
        let listens = self.values.flag(SPEECH_FALLBACK, false);
        rows.push(
            self.switch(
                SPEECH_FALLBACK,
                "audio_sync_setting_title",
                "audio_sync_setting_description",
                false,
            )
            .enabled(self.here && saved.enabled),
        );
        let model = &self.a.native_settings.lists.speech;
        // Without its library a model that is already there can only be deleted.
        if saved.enabled && listens || !model.supported && model.downloaded {
            rows.push(self.speech_model(model));
        }
        if saved.enabled && listens {
            let high = raw(SPEECH_SAMPLING).is_some_and(|mode| mode.trim().eq_ignore_ascii_case("HIGH"));
            let current = SAMPLING[usize::from(high)];
            let title = say(self.cx, "audio_sync_sampling_title");
            let about = say(self.cx, "audio_sync_sampling_description");
            let row = Row::open(SPEECH_SAMPLING, title, about, move |v, cx| {
                let show = move |_: &Desktop, cx: &Context<Player>| {
                    let pick = |(mode, name): (&'static str, &'static str)| {
                        let about = say(cx, &format!("{name}_description"));
                        saves(say(cx, name), mode == current.0, SPEECH_SAMPLING, mode.to_owned()).about(about)
                    };
                    Dialog {
                        message: about.into(),
                        ..one_of(title, SAMPLING.map(pick).into())
                    }
                };
                v.ask_setting(show, cx);
            });
            rows.push(row.value(say(self.cx, current.1)).enabled(self.here));
        }
        rows
    }

    fn speech_model(&self, model: &nuvio_gpui_tracking::SpeechModelState) -> Row {
        let about = if !model.supported {
            let error = model.error.clone();
            error.unwrap_or_else(|| say(self.cx, "addons_badge_unavailable").to_owned())
        } else if model.downloading {
            let done = Arg::Number((model.progress * 100.) as i32);
            fill(self.cx, "audio_sync_model_downloading", &[done])
        } else {
            let says = match (model.downloaded, &model.error) {
                (true, _) => "audio_sync_model_ready",
                (false, Some(_)) => "audio_sync_model_failed",
                (false, None) => "audio_sync_model_description",
            };
            say(self.cx, says).to_owned()
        };
        let does = if model.downloaded {
            "audio_sync_model_delete"
        } else {
            "audio_sync_model_download"
        };
        let size = Arg::Number(model.size_mb as i32);
        let title = fill(self.cx, "audio_sync_model_title", &[size]);
        let usable = if model.supported {
            self.here
        } else {
            model.downloaded
        };
        Row::open("speech-model", title, about, |v, cx| {
            let Some(data) = v.app().data.clone() else { return };
            // What it does from here on is told by the services.
            rt().spawn(async move { data.tracking().change_speech_model() });
            cx.notify();
        })
        .value(say(self.cx, does))
        .enabled(!model.downloading && usable)
    }

    fn up_next(&self) -> Div {
        const MODES: [(NextEpisodeThresholdMode, &str); 2] = [
            (
                NextEpisodeThresholdMode::Percentage,
                "settings_playback_threshold_mode_percentage",
            ),
            (
                NextEpisodeThresholdMode::MinutesBeforeEnd,
                "settings_playback_threshold_mode_minutes_before_end",
            ),
        ];
        let next = service::up_next(|key| self.values.raw(key));
        let streams = self.stream_choice();
        let plays = next.auto_play_next_episode_enabled;
        let mut rows = vec![self.switch(
            service::UP_NEXT_AUTO,
            "settings_playback_auto_play_next_episode",
            "settings_playback_auto_play_next_episode_description",
            plays,
        )];
        if plays && streams.mode == SourceMode::Manual {
            rows.push(self.switch(
                service::UP_NEXT_FALLBACK,
                "settings_playback_auto_play_next_episode_fallback",
                "settings_playback_auto_play_next_episode_fallback_description",
                next.auto_play_next_episode_fallback_enabled,
            ));
        }
        if plays {
            rows.push(self.switch(
                service::STILL_WATCHING,
                "settings_playback_still_watching",
                "settings_playback_still_watching_description",
                next.still_watching_enabled,
            ));
        }
        if plays && next.still_watching_enabled {
            let episodes = next.still_watching_episode_threshold as f32;
            rows.push(self.slider(
                service::STILL_WATCHING_THRESHOLD,
                "settings_playback_still_watching_threshold",
                "",
                (episodes, 2.0..=6., 1.),
                |value, _| value.to_string(),
            ));
        }
        rows.push(self.switch(
            keys::PREFER_BINGE_GROUP,
            "settings_playback_prefer_binge_group",
            "settings_playback_prefer_binge_group_description",
            streams.prefer_binge_group,
        ));
        if streams.prefer_binge_group {
            rows.push(self.switch(
                keys::REUSE_BINGE_GROUP,
                "settings_playback_reuse_binge_group",
                "settings_playback_reuse_binge_group_description",
                streams.reuse_binge_group,
            ));
        }
        rows.push(self.switch(
            service::UP_NEXT_PRELOAD,
            "settings_playback_preload_next_episode",
            "settings_playback_preload_next_episode_description",
            next.preload_next_episode_sources,
        ));
        rows.push(self.choose(
            service::UP_NEXT_MODE,
            "settings_playback_threshold_mode",
            next.threshold_mode,
            &MODES,
            |_| None,
            |mode| mode.as_str().into(),
        ));
        let shown = |key: &'static str| {
            move |value: f32, cx: &gpui::App| {
                let value = (value * 10.).round() / 10.;
                fill(cx, key, &[Arg::Text(&value.to_string())])
            }
        };
        rows.push(match next.threshold_mode {
            NextEpisodeThresholdMode::MinutesBeforeEnd => self.slider(
                service::UP_NEXT_MINUTES,
                "settings_playback_threshold_minutes",
                "settings_playback_minutes_before_end_description",
                (next.threshold_minutes_before_end, 0.0..=3.5, 0.5),
                shown("settings_playback_minutes_value"),
            ),
            NextEpisodeThresholdMode::Percentage => self.slider(
                service::UP_NEXT_PERCENT,
                "settings_playback_threshold_percentage",
                "settings_playback_threshold_percentage_description",
                (next.threshold_percent, 97.0..=100., 0.5),
                shown("settings_playback_threshold_percentage_value"),
            ),
        });
        self.section("settings_playback_section_next_episode", rows)
    }

    fn skip(&self) -> Div {
        const SEGMENTS: [(Segment, &str); 4] = [
            (Segment::Intro, "settings_playback_auto_skip_intro"),
            (Segment::Recap, "settings_playback_auto_skip_recap"),
            (Segment::Outro, "settings_playback_auto_skip_outro"),
            (Segment::MovieCredits, "settings_playback_auto_skip_movie_credits"),
        ];
        let chosen = |values: &Values| service::skip_settings(|key| values.raw(key)).auto_skip_segment_types;
        let settings = service::skip_settings(|key| self.values.raw(key));
        let skipped = &settings.auto_skip_segment_types;
        let names = SEGMENTS.iter().filter(|(kind, _)| skipped.contains(kind));
        let names: Vec<_> = names.map(|(_, key)| say(self.cx, key)).collect();
        let summary = if names.is_empty() {
            say(self.cx, "settings_playback_auto_skip_none").to_owned()
        } else {
            names.join(", ")
        };
        let title = say(self.cx, "settings_playback_auto_skip_segments");
        let ask = move |v: &mut Player, cx: &mut Context<Player>| {
            let show = move |a: &Desktop, cx: &Context<Player>| {
                let skipped = a.setting_values().map(chosen).unwrap_or_default();
                let pick = |(kind, key): (Segment, &str)| {
                    let on = skipped.contains(&kind);
                    let next = SkipSegmentsSettings::encode_auto_skip_csv(&flipped(&skipped, kind));
                    let about = say(cx, &format!("{key}_description"));
                    saves(say(cx, key), on, service::AUTO_SKIP, next).about(about)
                };
                Dialog {
                    many: true,
                    ..one_of(title, SEGMENTS.map(pick).into())
                }
            };
            v.ask_setting(show, cx);
        };
        let saved = |text: &str| match text.trim() {
            "" => say(self.cx, "settings_playback_not_set").to_owned(),
            text => text.to_owned(),
        };
        let mut rows = vec![
            self.switch(
                service::SKIP_INTRO,
                "settings_playback_skip_intro_outro_recap",
                "settings_playback_skip_intro_outro_recap_description",
                true,
            )
            .enabled(self.here),
            Row::open(service::AUTO_SKIP, title, summary, ask)
                .enabled(settings.skip_intro_enabled && self.here),
            self.switch(
                service::ANIME_SKIP,
                "settings_playback_anime_skip",
                "settings_playback_anime_skip_description",
                false,
            ),
        ];
        if settings.anime_skip_enabled {
            let title = say(self.cx, "settings_playback_anime_skip_client_id");
            let client = saved(&settings.anime_skip_client_id);
            let ask = |v: &mut Player, cx: &mut Context<Player>| v.ask_anime_skip_client(cx);
            rows.push(Row::open(service::ANIME_SKIP_CLIENT, title, client, ask));
        }
        rows.push(self.switch(
            service::SUBMIT_SEGMENTS,
            "settings_playback_intro_submit_enabled",
            "settings_playback_intro_submit_enabled_description",
            false,
        ));
        if settings.intro_submit_enabled {
            let title = say(self.cx, "settings_playback_introdb_api_key");
            let key = saved(&settings.intro_db_api_key);
            let ask = |v: &mut Player, cx: &mut Context<Player>| v.ask_introdb_key(cx);
            rows.push(Row::open(service::INTRODB_KEY, title, key, ask));
        }
        self.section("settings_playback_section_skip_segments", rows)
    }

    fn stream_choice(&self) -> StreamChoice {
        StreamChoice::load(|key| self.values.raw(key)).0
    }
    fn streams(&self) -> [Div; 2] {
        const HOURS: [i32; 9] = [1, 2, 3, 6, 12, 24, 48, 72, 168];
        const MODES: [(SourceMode, &str); 3] = [
            (
                SourceMode::Manual,
                "settings_playback_stream_selection_mode_manual",
            ),
            (
                SourceMode::FirstStream,
                "settings_playback_stream_selection_mode_first_stream",
            ),
            (
                SourceMode::RegexMatch,
                "settings_playback_stream_selection_mode_regex",
            ),
        ];
        const SCOPES: [(SourceScope, &str); 3] = [
            (
                SourceScope::AllSources,
                "settings_playback_source_scope_all_sources",
            ),
            (
                SourceScope::InstalledAddonsOnly,
                "settings_playback_source_scope_installed_addons_only",
            ),
            (
                SourceScope::EnabledPluginsOnly,
                "settings_playback_source_scope_enabled_plugins_only",
            ),
        ];
        let choice = self.stream_choice();
        let mut reuse = vec![self.switch(
            keys::REUSE_LAST_LINK_ENABLED,
            "settings_playback_reuse_last_link",
            "settings_playback_reuse_last_link_description",
            choice.reuse_last_link_enabled,
        )];
        if choice.reuse_last_link_enabled {
            let (key, current) = (
                keys::REUSE_LAST_LINK_CACHE_HOURS,
                choice.reuse_last_link_cache_hours,
            );
            let title = say(self.cx, "settings_playback_last_link_cache_duration");
            reuse.push(Row::open(key, title, duration(current, self.cx), move |v, cx| {
                let show = move |_: &Desktop, cx: &Context<Player>| {
                    let pick =
                        |hours: i32| saves(duration(hours, cx), hours == current, key, hours.to_string());
                    one_of(title, HOURS.map(pick).into())
                };
                v.ask_setting(show, cx);
            }));
        }
        let mut rows = vec![self.choose(
            keys::MODE,
            "settings_playback_stream_selection_mode",
            choice.mode,
            &MODES,
            described,
            |mode| stored(&mode),
        )];
        if choice.mode == SourceMode::RegexMatch {
            let shown = match choice.regex.trim() {
                "" => say(self.cx, "settings_playback_not_set").to_owned(),
                _ => choice.regex.clone(),
            };
            let title = say(self.cx, "settings_playback_regex_pattern");
            rows.push(Row::open(keys::REGEX, title, shown, |v, cx| {
                v.ask_stream_pattern(cx)
            }));
        }
        if choice.mode != SourceMode::Manual {
            let fallback = self.switch(
                keys::FALLBACK_ON_FAILURE,
                "settings_playback_fallback_next_source",
                "settings_playback_fallback_next_source_description",
                choice.fallback_on_failure,
            );
            rows.push(fallback.enabled(self.here));
        }
        if choice.mode != SourceMode::Manual && choice.fallback_on_failure {
            let sources = self.slider(
                keys::FALLBACK_MAX_SOURCES,
                "settings_playback_fallback_max_sources",
                "",
                (choice.fallback_max_sources as f32, 1.0..=10., 1.),
                |value, _| value.to_string(),
            );
            rows.push(sources.enabled(self.here));
            let start = choice.fallback_startup_timeout_seconds as f32;
            let start = self.slider(
                keys::FALLBACK_STARTUP_TIMEOUT_SECONDS,
                "settings_playback_fallback_startup_timeout",
                "",
                (start, 5.0..=45., 5.),
                |value, cx| seconds(value as i32, cx),
            );
            rows.push(start.enabled(self.here));
        }
        rows.push(wait_slider(choice.timeout_seconds, self.cx));
        rows.push(self.choose(
            keys::SOURCE,
            "settings_playback_source_scope",
            choice.source,
            &SCOPES,
            described,
            |source| stored(&source),
        ));
        if choice.source != SourceScope::EnabledPluginsOnly {
            rows.push(self.allowed(
                keys::SELECTED_ADDONS,
                "settings_playback_allowed_addons",
                "settings_playback_all_addons",
                choice.selected_addons.len(),
                |lists| &lists.addons,
            ));
        }
        if choice.source != SourceScope::InstalledAddonsOnly {
            rows.push(self.allowed(
                keys::SELECTED_PLUGINS,
                "settings_playback_allowed_plugins",
                "settings_playback_all_plugins",
                choice.selected_plugins.len(),
                |lists| &lists.plugins,
            ));
        }
        [
            self.section("settings_playback_section_stream_selection", reuse),
            self.section("settings_playback_section_stream_auto_play", rows),
        ]
    }

    /// Which of the installed ones may be used. None of them means all.
    fn allowed(
        &self,
        key: &'static str,
        title: &str,
        all: &'static str,
        count: usize,
        known: fn(&Lists) -> &Vec<String>,
    ) -> Row {
        let title = say(self.cx, title);
        let shown = if count == 0 {
            say(self.cx, all).to_owned()
        } else {
            let count = i32::try_from(count).unwrap_or(i32::MAX);
            fill(self.cx, "settings_playback_selected_count", &[Arg::Number(count)])
        };
        Row::open(key, title, shown, move |v, cx| {
            let show = move |a: &Desktop, cx: &Context<Player>| {
                let known = known(&a.native_settings.lists);
                let saved = a.setting_values().map(|values| values.text(key));
                let saved = saved.and_then(|saved| serde_json::from_str::<Vec<String>>(&saved).ok());
                let saved = saved.unwrap_or_default();
                // One that is not installed any more is dropped by the next change.
                let chosen: Vec<_> = known.iter().filter(|name| saved.contains(name)).collect();
                let everything = saves(say(cx, all), chosen.is_empty(), key, "[]".into());
                let pick = |name: &String| {
                    let mut next = flipped(&chosen, name);
                    next.sort();
                    let next = serde_json::to_string(&next).unwrap_or_default();
                    saves(name, chosen.contains(&name), key, next)
                };
                let nothing = known
                    .is_empty()
                    .then(|| note(say(cx, "settings_playback_no_items_available")));
                let hint = note(say(cx, "settings_playback_dialog_save_close"));
                let picks = std::iter::once(everything).chain(known.iter().map(pick));
                Dialog {
                    many: true,
                    bare: true,
                    foot: nothing.into_iter().chain([hint]).collect(),
                    ..one_of(title, picks.collect())
                }
            };
            v.ask_setting(show, cx);
        })
    }

    fn p2p(&self) -> Div {
        const PROFILES: [(P2pTorrentProfile, &str); 3] = [
            (P2pTorrentProfile::Soft, "settings_p2p_profile_soft"),
            (P2pTorrentProfile::Balanced, "settings_p2p_profile_balanced"),
            (P2pTorrentProfile::Fast, "settings_p2p_profile_fast"),
        ];
        const IN_MEMORY: &str = "settings_p2p_cache_memory_only";
        const SIZES: [(P2pCacheSize, &str); 5] = [
            (P2pCacheSize::MemoryOnly, IN_MEMORY),
            (P2pCacheSize::None, "settings_p2p_cache_none"),
            (P2pCacheSize::Gb2, "settings_p2p_cache_2_gb"),
            (P2pCacheSize::Gb5, "settings_p2p_cache_5_gb"),
            (P2pCacheSize::Gb10, "settings_p2p_cache_10_gb"),
        ];
        let saved = P2pSettings::from_storage(|key| self.values.raw(key));
        let engines = self.a.data.as_ref().map(|data| &data.engines);
        let there = engines.is_some_and(|engines| engines.torrent_available());
        let allow = Row::switch(
            P2P,
            say(self.cx, "settings_p2p_title"),
            say(self.cx, "settings_p2p_subtitle"),
            saved.p2p_enabled,
            |on, v, cx| {
                if on {
                    v.ask_setting(consent, cx);
                } else {
                    v.save_settings(vec![(P2P, Some("false".into()))], cx);
                }
            },
        );
        let rows = vec![
            allow.enabled(there || saved.p2p_enabled),
            self.switch(
                HIDE_TORRENT_STATS,
                "settings_p2p_hide_stats_title",
                "settings_p2p_hide_stats_subtitle",
                false,
            ),
            self.choose(
                TORRENT_PROFILE,
                "settings_p2p_profile_title",
                saved.torrent_profile,
                &PROFILES,
                described,
                |profile| stored(&profile),
            ),
            self.choose(
                TORRENT_CACHE,
                "settings_p2p_cache_size_title",
                saved.cache_size,
                &SIZES,
                |name| described(name).filter(|_| name == IN_MEMORY),
                |size| cache_name(size).into(),
            ),
            self.clear_torrents(there, saved.p2p_enabled),
        ];
        self.section("settings_playback_section_p2p", rows)
    }

    fn clear_torrents(&self, there: bool, on: bool) -> Row {
        let torrents = &self.a.torrents;
        let (now, cache) = (&torrents.now.state, &torrents.now.cache);
        let playing = *now != nuvio_engines::p2p::P2pStreamingState::Idle;
        // Clearing starts the engine, which on Linux waits for the user to want it.
        let offered = there && (on || !cfg!(target_os = "linux"));
        let sized = |key: &str, bytes: u64| {
            let size = crate::desktop::torrents::size(bytes);
            fill(self.cx, key, &[Arg::Text(&size)])
        };
        let about = if !offered {
            String::new()
        } else if cache.is_clearing {
            say(self.cx, "settings_p2p_clear_cache_clearing").into()
        } else if playing {
            say(self.cx, "settings_p2p_clear_cache_playback_active").into()
        } else {
            match torrents.cleared {
                Some(None) => say(self.cx, "settings_p2p_clear_cache_failed").into(),
                Some(Some(bytes)) => sized("settings_p2p_clear_cache_done", bytes),
                None if !cache.has_measurement => {
                    say(self.cx, "settings_p2p_clear_cache_usage_pending").into()
                }
                None => sized("settings_p2p_clear_cache_usage", cache.used_bytes),
            }
        };
        let title = say(self.cx, "settings_p2p_clear_cache_title");
        Row::open("torrent-cache", title, about, |v, cx| v.clear_torrent_cache(cx))
            .enabled(offered && !cache.is_clearing && !playing)
    }
}

fn described(name: &str) -> Option<String> {
    Some(format!("{name}_description"))
}
/// The name a choice is saved under.
fn stored(value: &impl serde::Serialize) -> String {
    let name = serde_json::to_value(value).unwrap_or_default();
    name.as_str().unwrap_or_default().to_owned()
}
fn cache_name(size: P2pCacheSize) -> &'static str {
    match size {
        P2pCacheSize::MemoryOnly => "MEMORY_ONLY",
        P2pCacheSize::None => "NONE",
        P2pCacheSize::Gb2 => "GB_2",
        P2pCacheSize::Gb5 => "GB_5",
        P2pCacheSize::Gb10 => "GB_10",
    }
}
/// `chosen` with `one` in or out.
fn flipped<T: PartialEq + Copy>(chosen: &[T], one: T) -> Vec<T> {
    let rest = chosen.iter().copied().filter(|other| *other != one);
    let new = (!chosen.contains(&one)).then_some(one);
    rest.chain(new).collect()
}
/// An answer that saves `value` under `key`.
pub(super) fn saves(label: impl Into<String>, chosen: bool, key: &'static str, value: String) -> Pick {
    Pick::new(label, chosen, move |v, cx| {
        v.save_settings(vec![(key, Some(value.clone()))], cx);
    })
}

/// `P2pConsentDialog`.
fn consent(_: &Desktop, cx: &Context<Player>) -> Dialog {
    Dialog {
        title: say(cx, "p2p_consent_title").into(),
        message: say(cx, "p2p_consent_body").into(),
        buttons: vec![
            dialog::Button::plain(say(cx, "p2p_consent_cancel"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
            }),
            dialog::Button::accent(say(cx, "p2p_consent_enable"), |v, window, cx| {
                v.close_setting_dialog(window, cx);
                v.save_settings(vec![(P2P, Some("true".into()))], cx);
            }),
        ],
        ..Default::default()
    }
}

fn seconds(value: i32, cx: &gpui::App) -> String {
    fill(cx, "settings_playback_timeout_seconds", &[Arg::Number(value)])
}
fn duration(hours: i32, cx: &gpui::App) -> String {
    let (count, key) = match hours {
        1 => (1, "settings_playback_duration_hour_one"),
        24 => (1, "settings_playback_duration_day_one"),
        _ if hours > 24 && hours % 24 == 0 => (hours / 24, "settings_playback_duration_days"),
        _ => (hours, "settings_playback_duration_hours"),
    };
    fill(cx, key, &[Arg::Number(count)])
}
/// How long sources are compared. It slides over the values there are, not over the seconds.
fn wait_slider(current: i32, cx: &gpui::App) -> Row {
    const STEPS: [i32; 16] = auto_play::STREAM_AUTO_PLAY_TIMEOUT_VALUES;
    let at = |value: f32| STEPS[(value.round().max(0.) as usize).min(STEPS.len() - 1)];
    let shown = move |value: f32, cx: &gpui::App| match at(value) {
        0 => say(cx, "settings_playback_timeout_instant").to_owned(),
        i32::MAX => say(cx, "settings_playback_timeout_unlimited").to_owned(),
        value => seconds(value, cx),
    };
    let save = move |value: f32, v: &mut Player, cx: &mut Context<Player>| {
        v.save_settings(vec![(keys::TIMEOUT_SECONDS, Some(at(value).to_string()))], cx);
    };
    let place = STEPS.iter().position(|value| *value == current).unwrap_or(0);
    let last = (STEPS.len() - 1) as f32;
    let slider = Slider::new(place as f32, 0.0..=last, 1., shown, save).looks(controls::Look::Beside);
    Row::slider(
        keys::TIMEOUT_SECONDS,
        say(cx, "settings_playback_stream_timeout"),
        say(cx, "settings_playback_stream_timeout_description"),
        slider,
    )
}

fn subtitle_languages(values: &Values) -> (String, Option<String>) {
    let read = |key| values.raw(key).and_then(|code| service::subtitle_language(&code));
    let preferred = read(service::SUBTITLE).unwrap_or_else(|| subtitle_option::NONE.into());
    (preferred, read(service::SUBTITLE_SECONDARY))
}
fn prefers_a_subtitle_language(preferred: &str, secondary: Option<&str>) -> bool {
    let device = service::device_caption_languages();
    nuvio_player::languages::has_preferred_subtitle_language(preferred, secondary, &device)
}

const PATTERNS: [(&str, &str); 13] = [
    ("any_1080p", "(2160p|4k|1080p)"),
    ("quality_4k_remux", "(2160p|4k|remux)"),
    ("quality_1080p_standard", r"(1080p|full\s*hd)"),
    ("quality_720p_smaller", "(720p|webrip|web-dl)"),
    ("web_sources", r"(web[-\s]?dl|webrip)"),
    ("bluray_quality", "(bluray|b[dr]rip|remux)"),
    ("hevc_x265", r"(hevc|x265|h\.265)"),
    ("avc_x264", r"(x264|h\.264|avc)"),
    ("hdr_dolby_vision", r"(hdr|hdr10\+?|dv|dolby\s*vision)"),
    ("dolby_atmos_dts", r"(atmos|truehd|dts[-\s]?hd|dtsx?)"),
    ("english", r"(\beng\b|english)"),
    ("no_cam_ts", r"^(?!.*\b(cam|hdcam|ts|telesync)\b).*$"),
    (
        "no_remux_hdr",
        r"(?is)^(?!.*\b(hdr|hdr10|dv|dolby|vision|hevc|remux|2160p)\b).+$",
    ),
];
fn pattern_chip((name, pattern): (&'static str, &'static str), cx: &Context<Player>) -> Stateful<Div> {
    let label = say(cx, &format!("settings_playback_regex_preset_{name}"));
    words(14., 20.)
        .id(name)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .px(px(14.))
        .around(8.)
        .rounded(px(20.))
        .bg(gpui::rgba(0xf5f7f81a))
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_2().border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| {
            let a = v.app();
            a.native_settings.text_error.clear();
            pattern.clone_into(a.fields.get_mut(Field::SettingText));
            a.fields.focus_on(Field::SettingText);
            cx.notify();
        }))
        .child(label)
}

impl Player {
    fn choose_language(&mut self, key: &'static str, code: Option<&'static str>, cx: &mut Context<Self>) {
        let normal = if key == service::AUDIO || key == service::AUDIO_SECONDARY {
            service::audio_language
        } else {
            service::subtitle_language
        };
        let mut writes: Vec<Write> = vec![(key, code.and_then(normal))];
        // `clearShowOnlyPreferredWithoutLanguage`.
        if let Some(mut values) = self.app().setting_values().cloned() {
            values.apply(&writes);
            let (preferred, secondary) = subtitle_languages(&values);
            if values.flag(service::SUBTITLE_SHOW_PREFERRED, false)
                && !prefers_a_subtitle_language(&preferred, secondary.as_deref())
            {
                writes.push((service::SUBTITLE_SHOW_PREFERRED, Some("false".into())));
            }
        }
        self.save_settings(writes, cx);
    }

    fn ask_anime_skip_client(&mut self, cx: &mut Context<Self>) {
        let question = self.saved_text(
            service::ANIME_SKIP_CLIENT,
            "settings_playback_anime_skip_client_id",
            cx,
        );
        let save = |client: String, v: &mut Player, cx: &mut Context<Player>| {
            v.drop_setting_dialog(cx);
            v.save_settings(vec![(service::ANIME_SKIP_CLIENT, Some(client))], cx);
        };
        self.ask_text(question, save, cx);
    }

    /// The key is saved once IntroDB says that it knows it.
    fn ask_introdb_key(&mut self, cx: &mut Context<Self>) {
        let mut question = self.saved_text(service::INTRODB_KEY, "settings_playback_introdb_api_key", cx);
        question.secret = true;
        let before = question.text.clone();
        let save = move |key: String, v: &mut Player, cx: &mut Context<Player>| {
            if key.is_empty() || key == before {
                v.drop_setting_dialog(cx);
                if key != before {
                    v.save_settings(vec![(service::INTRODB_KEY, Some(key))], cx);
                }
                return;
            }
            let a = v.app();
            let Some(data) = a.data.clone() else { return };
            a.native_settings.asking = true;
            a.native_settings.text_error.clear();
            let (profile, asked) = (data.profile, key.clone());
            let work = rt().spawn(async move { data.tracking().introdb_knows(&asked).await });
            cx.spawn(async move |this, cx| {
                let known = work.await.unwrap_or(false);
                let _ = this.update(cx, |v, cx| {
                    let Some(a) = v.desktop.as_mut() else { return };
                    a.native_settings.asking = false;
                    cx.notify();
                    if a.data.as_ref().is_none_or(|data| data.profile != profile) {
                        return;
                    }
                    if known {
                        v.drop_setting_dialog(cx);
                        v.save_settings(vec![(service::INTRODB_KEY, Some(key))], cx);
                    } else {
                        let error = say(cx, "settings_playback_introdb_invalid_api_key");
                        a.native_settings.text_error = error.into();
                    }
                });
            })
            .detach();
            cx.notify();
        };
        self.ask_text(question, save, cx);
    }

    /// Asks for a text that is saved under `key`, with what it is for above the field.
    fn saved_text(&mut self, key: &'static str, title: &'static str, cx: &Context<Self>) -> TextQuestion {
        let saved = playback::read(self.app()).map(|values| values.text(key));
        TextQuestion {
            title: say(cx, title),
            text: saved.unwrap_or_default(),
            secret: false,
            clears: false,
            above: Rc::new(move |_: &Desktop, cx: &Context<Player>| {
                let about = note(say(cx, &format!("{title}_description")));
                about.text_color(rgb(dialog::TEXT_SECONDARY)).into_any_element()
            }),
        }
    }

    /// The pattern a stream has to match, with some to start from.
    fn ask_stream_pattern(&mut self, cx: &mut Context<Self>) {
        let above = |_: &Desktop, cx: &Context<Player>| {
            let presets = div()
                .id("pattern-presets")
                .flex()
                .gap(px(8.))
                .pb(px(4.))
                .overflow_x_scroll()
                .steer(gpui::Axis::Horizontal, cx)
                .children(PATTERNS.map(|preset| pattern_chip(preset, cx)));
            let caption = words(14., 20.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .font_weight(FontWeight::SEMIBOLD);
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(note(say(cx, "settings_playback_regex_matches_against")))
                .child(caption.child(say(cx, "settings_playback_presets")))
                .child(presets)
                .into_any_element()
        };
        let saved = self.app().setting_values();
        let question = TextQuestion {
            text: saved.map(|values| values.text(keys::REGEX)).unwrap_or_default(),
            title: say(cx, "settings_playback_regex_pattern"),
            secret: false,
            clears: true,
            above: Rc::new(above),
        };
        let save = |text: String, v: &mut Player, cx: &mut Context<Player>| {
            if !text.is_empty() && !auto_play::is_valid_regex(&text) {
                let error = say(cx, "settings_playback_invalid_regex_pattern");
                v.app().native_settings.text_error = error.into();
                cx.notify();
                return;
            }
            v.drop_setting_dialog(cx);
            v.save_settings(vec![(keys::REGEX, Some(text))], cx);
        };
        self.ask_text(question, save, cx);
    }
}

/// `AVAILABLE_LANGUAGE_OPTIONS`.
#[rustfmt::skip]
const LANGUAGES: [(&str, &str); 78] = [
    ("af", "lang_afrikaans"), ("sq", "lang_albanian"), ("am", "lang_amharic"), ("ar", "lang_arabic"),
    ("hy", "lang_armenian"), ("az", "lang_azerbaijani"), ("eu", "lang_basque"), ("be", "lang_belarusian"),
    ("bn", "lang_bengali"), ("bs", "lang_bosnian"), ("bg", "lang_bulgarian"), ("my", "lang_burmese"),
    ("ca", "lang_catalan"), ("zh", "lang_chinese"), ("zh-CN", "lang_chinese_simplified"),
    ("zh-TW", "lang_chinese_traditional"), ("hr", "lang_croatian"), ("cs", "lang_czech"),
    ("da", "lang_danish"), ("nl", "lang_dutch"), ("en", "lang_english"), ("et", "lang_estonian"),
    ("tl", "lang_filipino"), ("fi", "lang_finnish"), ("fr", "lang_french"), ("gl", "lang_galician"),
    ("ka", "lang_georgian"), ("de", "lang_german"), ("el", "lang_greek"), ("gu", "lang_gujarati"),
    ("he", "lang_hebrew"), ("hi", "lang_hindi"), ("hu", "lang_hungarian"), ("is", "lang_icelandic"),
    ("id", "lang_indonesian"), ("ga", "lang_irish"), ("it", "lang_italian"), ("ja", "lang_japanese"),
    ("kn", "lang_kannada"), ("kk", "lang_kazakh"), ("km", "lang_khmer"), ("ko", "lang_korean"),
    ("lo", "lang_lao"), ("lv", "lang_latvian"), ("lt", "lang_lithuanian"), ("mk", "lang_macedonian"),
    ("ms", "lang_malay"), ("ml", "lang_malayalam"), ("mt", "lang_maltese"), ("mr", "lang_marathi"),
    ("mn", "lang_mongolian"), ("ne", "lang_nepali"), ("no", "lang_norwegian"), ("pa", "lang_punjabi"),
    ("fa", "lang_persian"), ("pl", "lang_polish"), ("pt", "lang_portuguese_portugal"),
    ("pt-BR", "lang_portuguese_brazil"), ("ro", "lang_romanian"), ("ru", "lang_russian"),
    ("sr", "lang_serbian"), ("si", "lang_sinhala"), ("sk", "lang_slovak"), ("sl", "lang_slovenian"),
    ("es", "lang_spanish"), ("es-419", "lang_spanish_latin_america"), ("sw", "lang_swahili"),
    ("sv", "lang_swedish"), ("ta", "lang_tamil"), ("te", "lang_telugu"), ("th", "lang_thai"),
    ("tr", "lang_turkish"), ("uk", "lang_ukrainian"), ("ur", "lang_urdu"), ("uz", "lang_uzbek"),
    ("vi", "lang_vietnamese"), ("cy", "lang_welsh"), ("zu", "lang_zulu"),
];

pub(super) fn language_name(code: &str) -> Option<&'static str> {
    let mut languages = LANGUAGES.iter();
    let known = languages.find(|(known, _)| known.eq_ignore_ascii_case(code))?;
    Some(known.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_saved_under_the_release_names() {
        assert_eq!(stored(&SourceMode::RegexMatch), "REGEX_MATCH");
        assert_eq!(stored(&SourceScope::InstalledAddonsOnly), "INSTALLED_ADDONS_ONLY");
        assert_eq!(stored(&P2pTorrentProfile::Fast), "FAST");
        for size in [
            P2pCacheSize::MemoryOnly,
            P2pCacheSize::None,
            P2pCacheSize::Gb2,
            P2pCacheSize::Gb5,
            P2pCacheSize::Gb10,
        ] {
            let read = |key: &str| (key == TORRENT_CACHE).then(|| cache_name(size).to_owned());
            assert_eq!(P2pSettings::from_storage(read).cache_size, size);
        }
    }

    #[test]
    fn every_language_is_found_again_after_it_is_saved() {
        for (code, name) in LANGUAGES {
            let audio = service::audio_language(code).unwrap();
            assert_eq!(language_name(&audio), Some(name), "{code} is saved as {audio}");
            assert_eq!(service::subtitle_language(code), Some(audio));
        }
    }

    #[test]
    fn the_patterns_to_start_from_are_valid() {
        for (name, pattern) in PATTERNS {
            assert!(auto_play::is_valid_regex(pattern), "{name}");
        }
    }

    #[test]
    fn choosing_one_of_several_again_takes_it_out() {
        assert_eq!(flipped(&["a", "b"], "a"), ["b"]);
        assert_eq!(flipped(&["a"], "b"), ["a", "b"]);
    }
}
