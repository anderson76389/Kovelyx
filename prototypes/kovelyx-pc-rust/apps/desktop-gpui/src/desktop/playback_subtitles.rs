//! What the subtitle panel shows and chooses. The lists and the rules come from the session's own
//! subtitles (`services/subtitles.rs`), or from libmpv alone in a player without a profile.
use super::*;
use nuvio_gpui_tracking::{SubtitleOption, SubtitlePanel};
use nuvio_player::subtitle_selection::SubtitleSelection;

impl Player {
    /// `playerControls`: languages, subtitles and what an alignment is doing.
    pub(crate) fn subtitle_panel(&self) -> Arc<SubtitlePanel> {
        if let Some(panel) = &self.output.subtitles {
            return panel.clone();
        }
        let tracks = &self.output.playback.subtitle_tracks;
        let fields = SubtitleSelection::build(tracks, &Default::default()).to_controls_fields();
        Arc::new(serde_json::from_value(fields.into()).unwrap_or_default())
    }

    /// The first one there is, when the video has none of its own that could be turned on.
    pub(crate) fn first_subtitle(&self) -> Option<SubtitleOption> {
        let none = self.output.playback.subtitle_tracks.is_empty();
        none.then(|| self.subtitle_panel().options.first().cloned())
            .flatten()
    }

    /// The tracks inside the video are chosen by their place, the add-ons' by their place in the list.
    pub(crate) fn choose_subtitle(&mut self, option: &SubtitleOption) {
        self.send(match (option.kind.as_str(), usize::try_from(option.index)) {
            ("addon", Ok(index)) => crate::player::Command::AddonSubtitle(index),
            _ => {
                let mut tracks = self.output.playback.subtitle_tracks.iter();
                let id = tracks
                    .find(|track| track.index == option.index)
                    .and_then(|track| track.id.parse().ok());
                crate::player::Command::Subtitle(id.unwrap_or(-1))
            }
        });
    }
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
impl Player {
    pub(crate) fn addon_subtitles(&self) -> Vec<SubtitleOption> {
        let mut options = self.subtitle_panel().options.clone();
        options.retain(|option| option.kind == "addon");
        options
    }
    pub(crate) fn addon_subtitle_selected(&self, index: usize) -> bool {
        let chosen = self
            .addon_subtitles()
            .iter()
            .any(|option| option.is_selected && option.index as usize == index);
        chosen
            && self
                .output
                .playback
                .subtitle_tracks
                .iter()
                .any(|track| track.selected && track.external)
    }
    pub(crate) fn choose_addon_subtitle(&mut self, index: usize, _: &mut Context<Self>) {
        self.send(crate::player::Command::AddonSubtitle(index));
    }
}
