//! Settings → Layout → Continue Watching (`ContinueWatchingPage.svelte`).
use super::controls::{Dialog, Pick, Row, one_of, say, section, titled};
use super::pieces::{Sample, samples, stroke};
use super::*;
use crate::services::continue_watching::Setting;
use gpui::{AnyElement, Rgba, linear_color_stop, linear_gradient, relative, rgba};
use nuvio_trackers::preferences::{ClickAction, SectionStyle, SortMode};
use std::rc::Rc;

const PAGE: &str = "settings_continue_watching";

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let Some(prefs) = &a.native_settings.continue_prefs else {
        return p;
    };
    let say = |key: &str| say(cx, &format!("{PAGE}_{key}"));
    let switch = |id: &'static str, title: &str, about: &str, on: bool, change: fn(bool) -> Setting| {
        Row::switch(id, say(title), say(about), on, move |on, v, cx| {
            v.change_continue_watching(change(on), cx)
        })
    };
    let visible = switch(
        "cw-visible",
        "show_title",
        "show_description",
        prefs.is_visible,
        Setting::Visible,
    );
    let style = |id: &'static str, value: SectionStyle, key: &str, drawing: AnyElement| Sample {
        id,
        label: say(&format!("style_{key}")),
        about: say(&format!("style_{key}_description")),
        chosen: prefs.style == value,
        height: 96.,
        over: false,
        drawing,
        run: Rc::new(move |v, cx| v.change_continue_watching(Setting::Style(value), cx)),
    };
    let styles = vec![
        style("cw-style-card", SectionStyle::Card, "card", card(a)),
        style("cw-style-wide", SectionStyle::Wide, "wide", wide(a)),
        style("cw-style-poster", SectionStyle::Poster, "poster", poster(a)),
    ];
    // Poster cards show no episodes: then these switches are about the calendar.
    let episodes = prefs.style != SectionStyle::Poster;
    let (thumbnails, thumbnails_about) = if episodes {
        (
            "use_episode_thumbnails_title",
            "use_episode_thumbnails_description",
        )
    } else {
        (
            "use_episode_thumbnails_calendar_title",
            "calendar_only_description",
        )
    };
    let mut next = vec![
        switch(
            "cw-thumbnails",
            thumbnails,
            thumbnails_about,
            prefs.use_episode_thumbnails,
            Setting::Thumbnails,
        ),
        switch(
            "cw-furthest",
            "up_next_title",
            "up_next_description",
            prefs.up_next_from_furthest_episode,
            Setting::Furthest,
        ),
        switch(
            "cw-unaired",
            "show_unaired_next_up_title",
            "show_unaired_next_up_description",
            prefs.show_unaired_next_up,
            Setting::Unaired,
        ),
        switch(
            "cw-premieres",
            "show_premieres_title",
            "show_premieres_description",
            prefs.show_premieres_in_cw,
            Setting::Premieres,
        ),
    ];
    if prefs.use_episode_thumbnails {
        let (title, about) = if episodes {
            ("blur_next_up_title", "blur_next_up_description")
        } else {
            ("blur_calendar_title", "calendar_only_description")
        };
        next.push(switch(
            "cw-spoilers",
            title,
            about,
            prefs.blur_next_up,
            Setting::Spoilers,
        ));
    }
    let clicked = CLICKS.iter().find(|(value, _)| *value == prefs.click_action);
    let clicked = clicked.map_or("", |(_, key)| say(key));
    next.push(Row::open(
        "cw-click",
        say("click_action_title"),
        clicked,
        |v, cx| v.ask_setting(clicks, cx),
    ));
    let sorted = SORTS.iter().find(|(value, _)| *value == prefs.sort_mode);
    let sorted = sorted.map_or("", |(_, key)| say(key));
    let sort = Row::open("cw-sort", say("sort_mode_title"), sorted, |v, cx| {
        v.ask_setting(sorts, cx)
    });
    let resume = switch(
        "cw-resume-launch",
        "resume_prompt_title",
        "resume_prompt_description",
        prefs.show_resume_prompt_on_launch,
        Setting::ResumePrompt,
    );
    p.child(section(say("section_visibility"), vec![visible], a, cx))
        .child(titled(say("section_card_style")).child(samples(styles, a, cx)))
        .child(section(say("section_up_next_behavior"), next, a, cx))
        .child(section(say("section_on_launch"), vec![resume], a, cx))
        .child(section(say("section_sort_order"), vec![sort], a, cx))
}

const CLICKS: [(ClickAction, &str); 3] = [
    (ClickAction::Stream, "click_action_stream"),
    (ClickAction::Details, "click_action_details"),
    (ClickAction::DetailsForUpcoming, "click_action_details_upcoming"),
];
const SORTS: [(SortMode, &str); 3] = [
    (SortMode::Default, "sort_mode_default"),
    (SortMode::StreamingStyle, "sort_mode_streaming"),
    (SortMode::SplitUpcoming, "sort_mode_split_upcoming"),
];
/// The choices with what each does. The dialog has no button: choosing closes it.
fn asked<T: PartialEq + Copy + 'static>(
    title: &str,
    options: [(T, &'static str); 3],
    current: Option<T>,
    change: fn(T) -> Setting,
    cx: &Context<Player>,
) -> Dialog {
    let pick = |(value, key): (T, &str)| {
        let choose =
            move |v: &mut Player, cx: &mut Context<Player>| v.change_continue_watching(change(value), cx);
        Pick::new(say(cx, &format!("{PAGE}_{key}")), Some(value) == current, choose)
            .about(say(cx, &format!("{PAGE}_{key}_desc")))
    };
    Dialog {
        bare: true,
        ..one_of(say(cx, &format!("{PAGE}_{title}")), options.map(pick).into())
    }
}
fn clicks(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let prefs = a.native_settings.continue_prefs.as_ref();
    let current = prefs.map(|prefs| prefs.click_action);
    asked("click_action_title", CLICKS, current, Setting::Click, cx)
}
fn sorts(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let prefs = a.native_settings.continue_prefs.as_ref();
    let current = prefs.map(|prefs| prefs.sort_mode);
    asked("sort_mode_title", SORTS, current, Setting::Sort, cx)
}

impl Player {
    fn change_continue_watching(&mut self, setting: Setting, cx: &mut Context<Self>) {
        if self.app().loading {
            return;
        }
        let Some(data) = self.app().data.clone() else {
            return;
        };
        self.job(
            async move {
                let prefs = data.set_continue_preference(setting)?;
                let rows = data.continue_watching(false)?;
                Ok((prefs, rows))
            },
            cx,
            |v, (prefs, rows), _| {
                v.app().native_settings.continue_prefs = Some(prefs);
                v.app().home.continue_rows = rows;
            },
        );
    }
}

// `ContinueWatchingStylePreview`.
const STILL: u32 = 0x49454fa6;
fn accent(a: &Desktop) -> u32 {
    shell::colors(a).secondary.to_rgb_u32()
}
/// How far something was watched.
fn progress(part: f32, height: f32, track: Rgba, a: &Desktop) -> Div {
    let done = div().h_full().w(relative(part)).bg(rgb(accent(a)));
    div()
        .w_full()
        .h(px(height))
        .flex_none()
        .rounded_full()
        .bg(track)
        .child(done.rounded_full())
}
fn card(a: &Desktop) -> AnyElement {
    let ground = shell::colors(a).background.to_rgb_u32() << 8;
    let shade = |from: u32, to: u32, top: f32, height: f32| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(relative(top))
            .h(relative(height))
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgba(from), 0.),
                linear_color_stop(rgba(to), 1.),
            ))
    };
    div()
        .relative()
        .w(px(100.))
        .h(px(56.))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(rgba(STILL))
        .child(shade(ground, ground | 115, 0., 0.6))
        .child(shade(ground | 115, ground | 230, 0.6, 0.4))
        .child(
            div()
                .absolute()
                .top(px(5.))
                .right(px(5.))
                .w(px(26.))
                .h(px(9.))
                .rounded(px(2.))
                .bg(rgba(ground | 204)),
        )
        .child(
            div()
                .absolute()
                .left(px(7.))
                .bottom(px(7.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(stroke(px(28.).into(), 5., rgba(0xffffff8c)))
                .child(stroke(px(58.).into(), 7., rgba(0xffffffbf))),
        )
        .child(
            progress(0.55, 3., rgba(0x0000004d), a)
                .w_auto()
                .absolute()
                .left(px(5.))
                .right(px(5.))
                .bottom(px(3.)),
        )
        .into_any_element()
}
fn wide(a: &Desktop) -> AnyElement {
    let surface = shell::colors(a).background_card.to_rgb_u32() << 8 | 204;
    div()
        .w(px(100.))
        .h(px(60.))
        .flex()
        .rounded(px(6.))
        .overflow_hidden()
        .bg(rgba(surface))
        .child(div().flex_none().w(px(40.)).h_full().bg(rgba(STILL)))
        .child(
            div()
                .flex_1()
                .p(px(4.))
                .flex()
                .flex_col()
                .justify_between()
                .child(stroke(relative(0.7).into(), 8., rgba(0xf5f7f833)))
                .child(stroke(relative(0.5).into(), 6., rgba(0xf5f7f824)))
                .child(progress(0.6, 4., rgba(accent(a) << 8 | 41), a)),
        )
        .into_any_element()
}
fn poster(a: &Desktop) -> AnyElement {
    let surface = rgb(shell::colors(a).background_elevated.to_rgb_u32());
    let bar = progress(0.45, 4., rgba(accent(a) << 8 | 41), a).w(px(40.));
    let pill = div().p(px(4.)).rounded_full().bg(surface).child(bar);
    div()
        .w(px(60.))
        .h(px(64.))
        .pb(px(6.))
        .flex()
        .items_end()
        .justify_center()
        .rounded(px(8.))
        .bg(rgba(STILL))
        .child(pill)
        .into_any_element()
}
