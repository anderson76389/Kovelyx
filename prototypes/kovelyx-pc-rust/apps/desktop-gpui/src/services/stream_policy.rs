//! The profile's automatic stream choice (`updateAutoPlayAfterStreamsChanged`).
use super::{
    Data, Result,
    stream_search::{EMBEDDED_GROUP_ID, Group, State},
    usenet,
};
pub use nuvio_core::stream_auto_play::{
    StreamAutoPlayMode as Mode, StreamAutoPlaySettings as Settings, StreamAutoPlaySource as Scope,
};
use nuvio_core::{
    meta::MetaDetails,
    stream_auto_play::{
        AutoPlayRequest, StreamAutoPlayEvaluation,
        cache::PersistedBingeGroup,
        evaluate_auto_play_stream, filename_matcher, is_regex_selection_configured, keys,
        next_episode::{NextEpisodePlan, SelectionDecision},
    },
    streams::StreamItem,
};
use nuvio_engines::{debrid::settings::DebridSettings, usenet::streams::BUILT_IN_USENET_GROUP_ID};
use std::{sync::Arc, time::Duration};

/// `STREAM_AUTO_PLAY_TIMEOUT_VALUES`: no limit, with one minute before the list is shown.
const UNLIMITED: i32 = i32::MAX;
const UNLIMITED_FALLBACK: Duration = Duration::from_secs(60);

impl Data {
    pub fn stream_policy(&self) -> Result<Settings> {
        // Loss of the database or malformed values must never opt anybody into autoplay.
        self.preference(keys::MODE)?;
        Ok(Settings::load(|key| self.preference(key).ok().flatten()).0)
    }

    /// The choice to make for a title about to be searched, or `None` when the user picks. A
    /// pattern that was never filled in counts as picking by hand.
    pub(crate) fn auto_play(&self, meta: &MetaDetails, video: &str) -> Option<AutoPlay> {
        let settings = self.stream_policy().ok()?;
        let chooses = match settings.mode {
            Mode::Manual => false,
            Mode::FirstStream => true,
            Mode::RegexMatch => is_regex_selection_configured(&settings.regex),
        };
        // A series remembers its kind of release, which also plays when the user picks by hand.
        let binge = (settings.prefer_binge_group && settings.reuse_binge_group)
            .then(|| self.binge_group(&meta.id))
            .flatten();
        (chooses || binge.is_some()).then(|| {
            let episode = meta.videos.iter().find(|e| e.id == video);
            AutoPlay {
                episode: (episode.and_then(|e| e.season), episode.and_then(|e| e.episode)),
                binge,
                ..self.choice(settings)
            }
        })
    }

    fn choice(&self, settings: Settings) -> AutoPlay {
        AutoPlay {
            waited: settings.timeout_seconds <= 0 || settings.timeout_seconds == UNLIMITED,
            debrid: self.debrid_settings(),
            binge: None,
            episode: (None, None),
            settings,
        }
    }

    /// How the next episode's source is chosen, or `None` when the user picks it.
    pub(crate) fn next_episode_policy(
        &self,
        starts_itself: bool,
        any_source: bool,
        binge_group: Option<&str>,
    ) -> Option<NextEpisode> {
        let choice = self.choice(self.stream_policy().ok()?);
        let plan = NextEpisodePlan::new(&choice.settings, starts_itself, any_source, binge_group);
        (plan.mode != Mode::Manual).then_some(NextEpisode { plan, choice })
    }
}

/// What the results so far lead to.
#[derive(Debug, PartialEq)]
pub(crate) enum Choice {
    /// Keep looking.
    Wait,
    /// Nothing fits: the user picks from the list.
    List,
    /// The match first, then what else fits, for when it cannot be opened.
    Play(Vec<StreamItem>),
}

pub(crate) struct AutoPlay {
    settings: Settings,
    debrid: Arc<DebridSettings>,
    /// The time to compare sources is over: the first match opens.
    waited: bool,
    /// The kind of release this title last played.
    binge: Option<PersistedBingeGroup>,
    episode: (Option<i32>, Option<i32>),
}

/// `launchPlayerNextEpisodeAutoPlay`: the rules for the episode after the one playing.
pub(crate) struct NextEpisode {
    plan: NextEpisodePlan,
    choice: AutoPlay,
}

impl NextEpisode {
    pub(crate) fn fallbacks(&self) -> usize {
        // `streamAutoPlayFallbackActive`.
        if self.choice.settings.mode == Mode::Manual {
            0
        } else {
            self.choice.fallbacks()
        }
    }
    pub(crate) fn startup_seconds(&self) -> u64 {
        self.choice.startup_seconds()
    }
    /// How long sources may be compared. Without it the first match plays.
    pub(crate) fn delay(&self) -> Option<Duration> {
        let seconds = self.choice.settings.timeout_seconds;
        (1..=30)
            .contains(&seconds)
            .then(|| Duration::from_secs(seconds.unsigned_abs().into()))
    }

    pub(crate) fn decide(&self, state: &State, waited: bool) -> Choice {
        let rows = selectable(state);
        let loading = !state.complete && state.groups.iter().any(|group| group.loading);
        let debrid = &self.choice.debrid;
        match self.plan.decide(
            &rows,
            loading,
            waited,
            &installed(state),
            debrid.can_resolve_playable_links(),
            debrid.active_resolver_provider_id(),
        ) {
            SelectionDecision::Selected(row) => self.with_fallbacks(*row, state),
            SelectionDecision::Waiting => Choice::Wait,
            SelectionDecision::ManualSelection => Choice::List,
        }
    }

    /// The search took too long, or ended early.
    pub(crate) fn decide_now(&self, state: &State) -> Choice {
        let debrid = &self.choice.debrid;
        self.plan
            .select(
                &selectable(state),
                &installed(state),
                debrid.can_resolve_playable_links(),
                debrid.active_resolver_provider_id(),
            )
            .map_or(Choice::List, |row| self.with_fallbacks(row, state))
    }

    fn with_fallbacks(&self, first: StreamItem, state: &State) -> Choice {
        let mut rows = vec![shown(first)];
        if self.fallbacks() > 0 {
            let others = self.choice.evaluate(state, false).ready_streams;
            rows.extend(
                others
                    .into_iter()
                    .filter(|row| *row != rows[0])
                    .collect::<Vec<_>>(),
            );
        }
        Choice::Play(rows)
    }
}

/// Built-in Usenet rows stand for releases kept elsewhere; the selector has to know them.
fn selectable(state: &State) -> Vec<StreamItem> {
    let mut rows = state.copies();
    for row in rows.iter_mut().filter(|row| usenet::Access::is_private_row(row)) {
        row.nzb_url.clone_from(&row.stream_type);
    }
    rows
}
fn shown(mut row: StreamItem) -> StreamItem {
    if usenet::Access::is_private_row(&row) {
        row.nzb_url = None;
    }
    row
}
fn installed(state: &State) -> Vec<String> {
    state
        .groups
        .iter()
        .filter(|group| is_installed(group))
        .map(|group| group.name.clone())
        .collect()
}

impl AutoPlay {
    /// How many sources may be opened one after the other when playback fails.
    pub(crate) fn fallbacks(&self) -> usize {
        if self.settings.fallback_on_failure {
            usize::try_from(self.settings.fallback_max_sources).unwrap_or_default()
        } else {
            0
        }
    }
    pub(crate) fn startup_seconds(&self) -> u64 {
        u64::try_from(self.settings.fallback_startup_timeout_seconds).unwrap_or(15)
    }

    /// When [`Self::on_timer`] is due after the search started.
    pub(crate) fn timer(&self) -> Option<Duration> {
        match self.settings.timeout_seconds {
            UNLIMITED => Some(UNLIMITED_FALLBACK),
            seconds => u64::try_from(seconds)
                .ok()
                .filter(|seconds| *seconds > 0)
                .map(Duration::from_secs),
        }
    }

    fn evaluate(&self, state: &State, binge_only: bool) -> StreamAutoPlayEvaluation {
        let group = self.binge.as_ref().map(|binge| binge.binge_group.as_str());
        let mut found = evaluate_auto_play_stream(
            &selectable(state),
            &AutoPlayRequest {
                mode: self.settings.mode,
                regex_pattern: &self.settings.regex,
                source: self.settings.source,
                installed_addon_names: &installed(state),
                selected_addons: &self.settings.selected_addons,
                selected_plugins: &self.settings.selected_plugins,
                preferred_binge_group: group,
                prefer_binge_group_in_selection: group.is_some(),
                binge_group_only: binge_only,
                debrid_enabled: self.debrid.can_resolve_playable_links(),
                active_resolver_provider_id: self.debrid.active_resolver_provider_id(),
            },
        );
        found.ready_streams = found.ready_streams.into_iter().map(shown).collect();
        found.stream = found.stream.map(shown);
        found
    }

    /// `streamAutoPlayBingeMatch`: the same release for this episode by its file name, then the
    /// same torrent.
    fn same_release(&self, state: &State) -> Option<Choice> {
        let binge = self.binge.as_ref()?;
        let rows = state.rows();
        let find = |fits: &dyn Fn(&StreamItem) -> bool| {
            rows.iter().position(|row| {
                row.behavior_hints.binge_group.as_deref() == Some(binge.binge_group.as_str()) && fits(row)
            })
        };
        let (season, episode) = self.episode;
        let by_name = binge.filename.as_deref().and_then(|name| {
            let next = filename_matcher::expected_next_filename(name, season, episode);
            find(&|row| filename_matcher::matches(row.behavior_hints.filename.as_deref(), Some(&next)))
        });
        let at = by_name.or_else(|| {
            let hash = binge.info_hash.as_deref()?;
            find(&|row| {
                row.info_hash
                    .as_deref()
                    .is_some_and(|other| other.eq_ignore_ascii_case(hash))
            })
        })?;
        // `readyStreams` is the whole list there, and what follows the match is tried after it.
        Some(Choice::Play(
            rows[at..].iter().map(|row| (**row).clone()).collect(),
        ))
    }

    /// `areAutoPlaySourcesLoaded`: every source the choice may come from has answered.
    fn sources_loaded(&self, state: &State) -> bool {
        state.complete
            || !state.groups.iter().any(|group| {
                group.loading
                    && match self.settings.source {
                        Scope::AllSources => true,
                        Scope::InstalledAddonsOnly => is_installed(group),
                        Scope::EnabledPluginsOnly => !is_installed(group),
                    }
            })
    }

    pub(crate) fn on_results(&self, state: &State) -> Choice {
        // A title's own streams are never chosen for the user.
        if state.groups.iter().any(|group| group.id == EMBEDDED_GROUP_ID) {
            return Choice::List;
        }
        if !self.waited
            && let Some(choice) = self.same_release(state)
        {
            return choice;
        }
        if self.waited || self.binge.is_some() {
            let found = self.evaluate(state, !self.waited);
            if found.stream.is_some() {
                return settle(found);
            }
        }
        if self.sources_loaded(state) {
            settle(self.evaluate(state, false))
        } else {
            Choice::Wait
        }
    }

    pub(crate) fn on_timer(&mut self, state: &State) -> Choice {
        if std::mem::replace(&mut self.waited, true) {
            return settle(self.evaluate(state, false));
        }
        let found = self.evaluate(state, false);
        // With nothing yet, or a torrent still being checked, the next answer decides.
        if found.stream.is_some()
            || (!found.has_pending_debrid_candidate && state.groups.iter().any(|g| !g.streams.is_empty()))
        {
            settle(found)
        } else {
            Choice::Wait
        }
    }
}

/// Built-in Usenet counts as an installed addon.
fn is_installed(group: &Group) -> bool {
    group.id.starts_with("addon:") || group.id == BUILT_IN_USENET_GROUP_ID
}

fn settle(found: StreamAutoPlayEvaluation) -> Choice {
    if found.stream.is_some() {
        Choice::Play(found.ready_streams)
    } else {
        Choice::List
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(id: &str, name: &str, streams: &[&str], loading: bool) -> Group {
        let row = |label: &&str| StreamItem {
            name: Some((*label).into()),
            url: Some(format!("https://media.example.invalid/{name}/{label}.mp4")),
            addon_name: name.into(),
            addon_id: id.into(),
            ..Default::default()
        };
        Group {
            id: id.into(),
            name: name.into(),
            streams: Arc::new(streams.iter().map(row).map(Arc::new).collect()),
            loading,
            failed: false,
        }
    }
    fn state(groups: Vec<Group>) -> State {
        let mut state = State::default();
        state.groups = groups;
        state
    }
    fn policy(edit: impl FnOnce(&mut Settings)) -> AutoPlay {
        let mut settings = Settings {
            mode: Mode::FirstStream,
            ..Default::default()
        };
        edit(&mut settings);
        AutoPlay {
            waited: settings.timeout_seconds <= 0 || settings.timeout_seconds == UNLIMITED,
            debrid: Arc::default(),
            binge: None,
            episode: (None, None),
            settings,
        }
    }
    fn names(choice: Choice) -> Vec<String> {
        match choice {
            Choice::Play(rows) => rows.into_iter().filter_map(|row| row.name).collect(),
            other => panic!("expected a match, got {other:?}"),
        }
    }

    #[test]
    fn sources_get_time_to_answer_before_the_first_match_opens() {
        let fast = || group("addon:fast", "Fast", &["1080p", "720p"], false);
        let partial = state(vec![group("addon:slow", "Slow", &[], true), fast()]);
        let mut choice = policy(|_| ());
        assert_eq!(choice.timer(), Some(Duration::from_secs(3)));
        assert_eq!(choice.on_results(&partial), Choice::Wait);
        assert_eq!(names(choice.on_timer(&partial)), ["1080p", "720p"]);
        // The slow source answered in time: the installed order decides.
        let whole = state(vec![group("addon:slow", "Slow", &["4k"], false), fast()]);
        assert_eq!(names(policy(|_| ()).on_results(&whole))[0], "4k");
        // Without a wait the first answer with a match is enough, and an empty one is not.
        let instant = policy(|settings| settings.timeout_seconds = 0);
        assert_eq!(instant.timer(), None);
        assert_eq!(names(instant.on_results(&partial))[0], "1080p");
        let nothing = state(vec![group("addon:slow", "Slow", &[], true)]);
        assert_eq!(instant.on_results(&nothing), Choice::Wait);
        // After the wait the next answer decides, and the end of the search shows the list.
        assert_eq!(choice.on_timer(&nothing), Choice::List);
        let mut late = policy(|_| ());
        assert_eq!(late.on_timer(&nothing), Choice::Wait);
        assert_eq!(names(late.on_results(&partial))[0], "1080p");
        assert_eq!(policy(|_| ()).on_results(&state(vec![])), Choice::List);
    }

    fn binge(mut state: State, names: &[(&str, &str)]) -> State {
        for group in &mut state.groups {
            let rows = Arc::make_mut(&mut group.streams);
            for row in rows {
                let row = Arc::make_mut(row);
                let name = row.name.clone().unwrap_or_default();
                if let Some((_, kind)) = names.iter().find(|(label, _)| *label == name) {
                    row.behavior_hints.binge_group = Some((*kind).into());
                    row.behavior_hints.filename = Some(format!("Show.S01E02.{name}.mkv"));
                }
            }
        }
        state
    }

    #[test]
    fn the_next_episode_plays_the_same_kind_of_release() {
        let next = |mode, starts_itself, any_source, group: Option<&str>| {
            let choice = policy(|settings| settings.mode = mode);
            let plan = NextEpisodePlan::new(&choice.settings, starts_itself, any_source, group);
            NextEpisode { plan, choice }
        };
        let kinds = [("4k", "web-4k"), ("1080p", "web-1080")];
        let whole = binge(
            state(vec![group("addon:a", "Addon", &["4k", "1080p"], false)]),
            &kinds,
        );
        let partial = binge(
            state(vec![
                group("addon:a", "Addon", &["4k", "1080p"], false),
                group("addon:b", "Slow", &[], true),
            ]),
            &kinds,
        );
        let manual = next(Mode::Manual, true, true, Some("web-1080"));
        assert_eq!(manual.delay(), Some(Duration::from_secs(3)));
        assert_eq!(
            names(manual.decide(&partial, false)),
            ["1080p"],
            "the known kind does not wait"
        );
        let unknown = next(Mode::Manual, true, true, None);
        assert_eq!(unknown.decide(&partial, false), Choice::Wait);
        assert_eq!(
            names(unknown.decide(&partial, true)),
            ["4k"],
            "several sources are not a problem"
        );
        assert_eq!(names(unknown.decide_now(&partial)), ["4k"]);
        // Asked for by the user with the setting off: only the same kind, else the panel.
        let asked = next(Mode::Manual, false, true, Some("gone"));
        assert_eq!(asked.decide(&whole, true), Choice::List);
        // The user's own rule, with what may be tried when it does not open.
        let mut ruled = next(Mode::FirstStream, true, true, Some("web-1080"));
        assert_eq!(names(ruled.decide(&whole, false)), ["1080p"]);
        ruled.choice.settings.fallback_on_failure = true;
        assert_eq!(names(ruled.decide(&whole, false)), ["1080p", "4k"]);
    }

    #[test]
    fn a_remembered_kind_of_release_plays_even_when_the_user_picks_by_hand() {
        let kinds = [("1080p", "web-1080")];
        let found = binge(
            state(vec![group("addon:a", "Addon", &["4k", "1080p", "720p"], true)]),
            &kinds,
        );
        let mut choice = policy(|settings| settings.mode = Mode::Manual);
        choice.episode = (Some(1), Some(2));
        choice.binge = Some(PersistedBingeGroup {
            binge_group: "web-1080".into(),
            filename: Some("Show.S01E01.1080p.mkv".into()),
            info_hash: None,
        });
        assert_eq!(names(choice.on_results(&found))[0], "1080p");
        choice.binge.as_mut().unwrap().filename = None;
        assert_eq!(names(choice.on_results(&found)), ["1080p"]);
        choice.binge.as_mut().unwrap().binge_group = "gone".into();
        assert_eq!(choice.on_results(&found), Choice::Wait);
        let whole = state(vec![group("addon:a", "Addon", &["4k"], false)]);
        assert_eq!(choice.on_results(&whole), Choice::List);
    }

    #[test]
    fn the_rule_and_the_allowed_sources_decide_what_matches() {
        let sources = |loading| {
            state(vec![
                group("addon:a", "Addon", &["720p", "1080p"], false),
                group("plugin:p", "Plugin", &["1080p plugin"], loading),
            ])
        };
        let rule = |source| {
            policy(|settings| {
                settings.mode = Mode::RegexMatch;
                settings.regex = r"(1080p|full\s*hd)".into();
                settings.source = source;
            })
        };
        assert_eq!(names(rule(Scope::AllSources).on_results(&sources(false))), [
            "1080p",
            "1080p plugin"
        ]);
        // A plugin still running does not hold back a choice limited to addons.
        assert_eq!(names(rule(Scope::InstalledAddonsOnly).on_results(&sources(true))), [
            "1080p"
        ]);
        assert_eq!(rule(Scope::AllSources).on_results(&sources(true)), Choice::Wait);
        assert_eq!(names(rule(Scope::EnabledPluginsOnly).on_results(&sources(false))), [
            "1080p plugin"
        ]);
        let none = policy(|settings| {
            settings.mode = Mode::RegexMatch;
            settings.regex = "(2160p|4k)".into();
        });
        assert_eq!(none.on_results(&sources(false)), Choice::List);
    }
}
