//! The badges of what is playing (`rememberPlayerBadges`): images of a badge pack, matched against what
//! the decoder reports and against the name of the source.
use super::*;
use nuvio_core::{
    badges::{self, StreamBadge},
    player_media_info::{PlayerMediaInfo, player_title_badges_with_filters},
};

#[derive(Default)]
pub(super) struct PlayerBadges {
    matched: Option<Playing>,
    pub(super) shown: Vec<StreamBadge>,
}
/// What the badges are for.
#[derive(Clone, PartialEq)]
struct Playing {
    media: Arc<PlayerMediaInfo>,
    language: String,
    names: Vec<String>,
}
impl Playing {
    /// The file and the name of the source, as far as they say something.
    fn names(row: Option<&StreamItem>) -> impl Iterator<Item = &str> {
        let names = row.map(|row| {
            [
                row.behavior_hints.filename.as_deref().unwrap_or_default(),
                row.label(),
            ]
        });
        let names = names.into_iter().flatten().map(str::trim);
        names.filter(|name| !name.is_empty())
    }
    fn is(&self, media: &Arc<PlayerMediaInfo>, language: &str, row: Option<&StreamItem>) -> bool {
        Arc::ptr_eq(&self.media, media) && self.language == language && self.names.iter().eq(Self::names(row))
    }
}

impl Player {
    /// Follows what plays. It is asked at every frame, so nothing is done while that stays the same.
    pub(crate) fn match_player_badges(&mut self, cx: &mut Context<Self>) {
        let playback = &self.output.playback;
        if self.commands.is_some() && playback.loading {
            return;
        }
        let Some(a) = self.desktop.as_mut() else { return };
        if self.commands.is_none() {
            a.stream_page.badges = PlayerBadges::default();
            return;
        }
        let audio = playback.audio_tracks.iter().find(|track| track.selected);
        let language = audio.map_or("", |track| track.language.trim());
        let (media, row) = (&self.output.media, a.stream_page.playing.as_ref());
        let last = a.stream_page.badges.matched.as_ref();
        if last.is_some_and(|last| last.is(media, language, row)) {
            return;
        }
        let Some(data) = a.data.clone() else { return };
        let now = Playing {
            media: media.clone(),
            language: language.to_owned(),
            names: Playing::names(row).map(str::to_owned).collect(),
        };
        if last.is_none_or(|last| last.names != now.names) {
            a.stream_page.badges.shown.clear();
        }
        a.stream_page.badges.matched = Some(now.clone());
        let matching = rt().spawn_blocking(move || {
            let pack = data.player_badge_pack()?;
            let label = nuvio_player::languages::language_label(&now.language);
            let languages: Vec<_> = [Some(now.language.as_str()).filter(|code| !code.is_empty()), label]
                .into_iter()
                .flatten()
                .map(str::to_owned)
                .collect();
            let filters = filters(&pack);
            let shown = player_title_badges_with_filters(true, &filters, &now.media, &languages, &now.names);
            Some((now, shown))
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some((of, shown))) = matching.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                let badges = &mut a.stream_page.badges;
                if badges.matched.as_ref() == Some(&of) && badges.shown != shown {
                    badges.shown = shown;
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

/// The filters of the player's pack. Compiling them takes a while, so the last ones are kept.
fn filters(pack: &badges::StreamBadgeRules) -> Arc<Vec<badges::CompiledStreamBadgeFilter>> {
    static LAST: std::sync::OnceLock<badges::CompiledBadgeRulesCache> = std::sync::OnceLock::new();
    LAST.get_or_init(Default::default).get(pack).filters()
}
