//! Watching a title again, which Simkl records: the question before a playback
//! (`RewatchPromptHost`) and the rewatch of one episode (`EpisodeRewatchActions`).
use super::*;
use crate::locale::tr;
use gpui::{Div, Stateful};
use nuvio_gpui_tracking::{EpisodeRewatchOutcome as Outcome, RewatchAnswer as Answer};

impl Player {
    /// The playback waits until this is answered or closed.
    pub(super) fn ask_rewatch(&mut self, open: bool, cx: &mut Context<Self>) {
        let window = self.main_window;
        let Some(a) = self.desktop.as_mut() else { return };
        if a.rewatch.is_some() == open {
            return;
        }
        a.rewatch = open.then(|| {
            if let Some(data) = &a.data {
                data.tracking().rewatch_question_shown();
            }
            let focus = cx.focus_handle();
            let asked = focus.clone();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| asked.focus(window, cx));
            });
            focus
        });
        cx.notify();
    }

    fn answer_rewatch(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let a = self.app();
        if a.rewatch.take().is_none() {
            return false;
        }
        if let Some(data) = &a.data {
            data.tracking().answer_rewatch(answer);
        }
        self.focus.focus(window, cx);
        cx.notify();
        true
    }
    pub(super) fn close_rewatch(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.answer_rewatch(Answer::Dismiss, window, cx)
    }

    /// `toggleEpisodeRewatched`: what became of it is said, and the service's news update the page.
    pub(super) fn set_episode_rewatched(
        &mut self,
        meta: Arc<MetaDetails>,
        video: String,
        rewatched: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(data) = self.app().data.clone() else {
            return;
        };
        let written = rt().spawn(async move {
            let episode = meta.videos.iter().find(|episode| episode.id == video)?;
            Some(
                data.tracking()
                    .set_episode_rewatched(&meta, episode, rewatched)
                    .await,
            )
        });
        cx.spawn(async move |this, cx| {
            let Ok(Some(outcome)) = written.await else { return };
            let _ = this.update(cx, |v, cx| {
                let text = match outcome {
                    Outcome::Marked => tr(cx, "detail_episode_marked_rewatched", ""),
                    Outcome::Unmarked => tr(cx, "detail_episode_marked_not_rewatched", ""),
                    Outcome::TooSoon => tr(cx, "detail_rewatch_too_soon", ""),
                    Outcome::NotRecorded => tr(cx, "detail_rewatch_not_recorded", ""),
                    Outcome::Failed => tr(cx, "detail_rewatch_update_failed", ""),
                    Outcome::Pending => return,
                };
                v.app().notify(text.to_owned());
                v.read_title_again(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

pub(super) fn overlay(a: &Desktop, window: &Window, cx: &Context<Player>) -> Option<Stateful<Div>> {
    let focus = a.rewatch.as_ref()?;
    let answer = |answer: Answer| {
        move |v: &mut Player, window: &mut Window, cx: &mut Context<Player>| {
            v.answer_rewatch(answer, window, cx);
        }
    };
    let text = dialog::words(14., 20.)
        .text_color(gpui::rgb(dialog::TEXT_SECONDARY))
        .child(tr(cx, "rewatch_prompt_subtitle", ""));
    let panel = dialog::Panel {
        id: "rewatch-question",
        title: tr(cx, "rewatch_prompt_title", "").into(),
        text: Some(text.into_any_element()),
        body: None,
        buttons: vec![
            dialog::Button::plain(tr(cx, "rewatch_prompt_dismiss", ""), answer(Answer::Decline)),
            dialog::Button::accent(tr(cx, "rewatch_prompt_confirm", ""), answer(Answer::Grant)),
        ],
    };
    Some(dialog::panel(
        panel,
        focus,
        answer(Answer::Dismiss),
        a,
        window,
        cx,
    ))
}
