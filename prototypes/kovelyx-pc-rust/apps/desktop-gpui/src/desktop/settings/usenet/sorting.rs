//! The custom sorting (`UsenetSortingPage.svelte`, `rankingEditing.ts`). What is changed stays a
//! draft until Save, which checks it and makes it the sorting of this profile's results.
use super::parts::{
    act, add_button, chip, chips, icon_button, put, small, switch_line, text_button, written,
};
use super::*;
use gpui::{AnyElement, ClipboardItem};
use nuvio_engines::usenet::ranking::{
    editing::{self, RankingPreview},
    profile::{
        StreamRankingAction as Action, StreamRankingCondition as Condition, StreamRankingField as About,
        StreamRankingKey as Key, StreamRankingOperator as Operator, StreamRankingProfile as Profile,
        StreamRankingRule as Rule, StreamRankingSort as Priority, StreamRankingTier as Tier,
        StreamReleaseQuality as Quality,
    },
};

const MAX_TIERS: usize = 24;
const MAX_RULES: usize = 80;
const MAX_CONDITIONS: usize = 8;
const RESOLUTIONS: [i32; 7] = [2160, 1440, 1080, 720, 576, 480, 360];
/// One release per line: name | size in GB | age in days | indexer.
const SAMPLES: &str = "\
Movie.2025.2160p.UHD.BluRay.REMUX.HDR.TrueHD.Atmos-FraMeSToR | 65 | 120
Movie.2025.1080p.BluRay.REMUX-CiNEPHiLES | 18 | 90
Movie.2025.2160p.WEB-DL.DDP.HDR-FLUX | 16 | 20
Movie.2025.2160p.WEB-DL-Unknown | 8 | 100
Movie.2025.1080p.WEB-DL.HEVC-NTb | 4 | 5
Movie.2025.720p.WEBRip-Other | 1 | 2";

// Where the fields stand in the form. Those of a rule belong to the one that is open.
const NAME: usize = 0;
const LANGUAGES: usize = 1;
const MOVIE_SIZE: usize = 2;
const EPISODE_SIZE: usize = 3;
const RULE_NAME: usize = 4;
/// The score, or how many results have to stay.
const RULE_NUMBER: usize = 5;
const CONDITIONS: usize = 6;
const TIERS: usize = CONDITIONS + MAX_CONDITIONS;
const _: () = assert!(TIERS + MAX_TIERS == FORM);

#[derive(Default)]
pub(super) struct Editor {
    draft: Option<Profile>,
    dirty: bool,
    error: Option<String>,
    /// The rule that is open.
    open: Option<usize>,
    /// The preview is about episodes.
    episodes: bool,
    preview: Option<RankingPreview>,
    preview_error: Option<String>,
}

const KEYS: [(Key, &str); 9] = [
    (Key::Tier, "usenet_ranking_key_tier"),
    (Key::Score, "usenet_ranking_key_score"),
    (Key::Language, "usenet_ranking_key_language"),
    (Key::Resolution, "usenet_ranking_key_resolution"),
    (Key::Quality, "usenet_ranking_key_quality"),
    (Key::Size, "usenet_ranking_key_size"),
    (Key::Age, "usenet_ranking_key_age"),
    (Key::Indexer, "usenet_ranking_key_indexer"),
    (Key::SizePreference, "usenet_ranking_key_size_preference"),
];
const ABOUT: [(About, &str); 12] = [
    (About::Title, "usenet_ranking_field_title"),
    (About::Group, "usenet_ranking_field_group"),
    (About::Quality, "usenet_ranking_key_quality"),
    (About::Resolution, "usenet_ranking_key_resolution"),
    (About::Codec, "usenet_ranking_field_codec"),
    (About::Visual, "usenet_ranking_field_visual"),
    (About::Audio, "usenet_ranking_field_audio"),
    (About::Language, "usenet_ranking_field_language"),
    (About::Indexer, "usenet_ranking_field_indexer"),
    (About::SizeGb, "usenet_ranking_key_size"),
    (About::AgeDays, "usenet_ranking_field_age"),
    (About::MediaType, "usenet_ranking_field_media"),
];
const ACTIONS: [(Action, &str); 3] = [
    (Action::Boost, "usenet_ranking_boost"),
    (Action::Exclude, "usenet_ranking_exclude"),
    (Action::Require, "usenet_ranking_require"),
];
/// The same in every language.
const QUALITIES: [(Quality, &str); 8] = [
    (Quality::Remux, "Remux"),
    (Quality::Bluray, "Blu-ray"),
    (Quality::WebDl, "WEB-DL"),
    (Quality::Webrip, "WEBRip"),
    (Quality::Hdtv, "HDTV"),
    (Quality::Dvd, "DVD"),
    (Quality::Cam, "CAM"),
    (Quality::Unknown, "Unknown"),
];
fn operator_key(operator: Operator) -> &'static str {
    match operator {
        Operator::Is => "usenet_ranking_is",
        Operator::IsNot => "usenet_ranking_is_not",
        Operator::Contains => "usenet_ranking_contains",
        Operator::Matches => "usenet_ranking_matches",
        Operator::AtLeast => "usenet_ranking_at_least",
        Operator::AtMost => "usenet_ranking_at_most",
    }
}
fn is_number(about: About) -> bool {
    matches!(about, About::Resolution | About::SizeGb | About::AgeDays)
}
fn operators(about: About) -> [Operator; 4] {
    let (third, fourth) = if is_number(about) {
        (Operator::AtLeast, Operator::AtMost)
    } else {
        (Operator::Contains, Operator::Matches)
    };
    [Operator::Is, Operator::IsNot, third, fourth]
}

fn moved<T>(list: &mut [T], from: usize, earlier: bool) {
    let to = if earlier {
        from.checked_sub(1)
    } else {
        Some(from + 1)
    };
    if let Some(to) = to.filter(|to| *to < list.len()) {
        list.swap(from, to);
    }
}
fn without<T>(list: &mut Vec<T>, at: usize) {
    if at < list.len() {
        list.remove(at);
    }
}
fn toggled<T: PartialEq>(list: &mut Vec<T>, value: T) {
    match list.iter().position(|one| *one == value) {
        Some(at) => {
            list.remove(at);
        }
        None => list.push(value),
    }
}
fn unused(profile: &Profile) -> Vec<(Key, &'static str)> {
    let used = |key: Key| profile.sort.iter().any(|one| one.key == key);
    KEYS.into_iter().filter(|(key, _)| !used(*key)).collect()
}
/// Something only sorts once its key is one of the priorities, so that is added when it is missing.
fn with_key(profile: &mut Profile, key: Key, at: usize) {
    if profile.sort.iter().all(|one| one.key != key) {
        profile
            .sort
            .insert(at.min(profile.sort.len()), Priority::new(key));
    }
}
fn add_tier(profile: &mut Profile, name: &str) {
    if profile.tiers.len() < MAX_TIERS {
        with_key(profile, Key::Tier, 0);
        profile.tiers.push(Tier {
            name: name.to_owned(),
            resolutions: vec![],
            qualities: vec![],
        });
    }
}
fn add_rule(profile: &mut Profile, name: &str) {
    if profile.rules.len() < MAX_RULES {
        with_key(profile, Key::Score, 1);
        profile.rules.push(Rule {
            name: name.to_owned(),
            enabled: true,
            action: Action::Boost,
            score: 100,
            match_any: false,
            conditions: vec![Condition {
                field: About::Group,
                operator: Operator::Is,
                value: String::new(),
            }],
            minimum_remaining: 0,
        });
    }
}
fn set_action(profile: &mut Profile, rule: usize, action: Action) {
    if let Some(rule) = profile.rules.get_mut(rule) {
        rule.action = action;
        if action == Action::Boost {
            with_key(profile, Key::Score, 1);
        }
    }
}
/// A new field keeps no value or operator that would not fit it.
fn set_about(condition: &mut Condition, about: About) {
    if condition.field != about {
        let number = is_number(about);
        *condition = Condition {
            field: about,
            operator: if number { Operator::AtLeast } else { Operator::Is },
            value: if number { "0".into() } else { String::new() },
        };
    }
}

/// "en, ja" as language codes, in order and in small letters.
fn languages_in(text: &str) -> Vec<String> {
    let codes = text.split(',').map(|code| code.trim().to_lowercase());
    codes.filter(|code| !code.is_empty()).collect()
}
/// Nothing is 0, and a comma is a decimal point. Less than 0 is no size.
fn size_in(text: &str) -> Option<f64> {
    let text = text.trim().replace(',', ".");
    if text.is_empty() {
        return Some(0.);
    }
    let written = text
        .chars()
        .all(|one| one.is_ascii_digit() || matches!(one, '.' | 'e' | 'E' | '+' | '-'));
    let size = text.parse::<f64>().ok().filter(|_| written)?;
    (size.is_finite() && size >= 0.).then_some(size)
}
fn whole_in(text: &str, positive: bool) -> Option<i32> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0);
    }
    text.parse().ok().filter(|number| !positive || *number >= 0)
}

/// Starts with the custom profile, or with what the chosen preset does.
pub(super) fn start(a: &mut Desktop) {
    let here = matches!(&a.page, Page::Setting(page) if page == SORTING);
    let ui = &mut a.native_settings.usenet;
    if let Some(saved) = ui.saved.as_ref().filter(|_| here && ui.editor.draft.is_none()) {
        ui.editor.draft = Some(editing::starting_draft(
            &saved.sources.ranking,
            saved.sources.sort,
        ));
        *a.fields.get_mut(Field::SettingArea) = SAMPLES.to_owned();
        write_fields(a);
    }
}
/// Puts the draft in the fields. One that already means the same keeps what is written in it, such
/// as "1." or "en, ".
fn write_fields(a: &mut Desktop) {
    let editor = &a.native_settings.usenet.editor;
    let Some(draft) = editor.draft.clone() else { return };
    let rule = editor.open.and_then(|open| draft.rules.get(open));
    let mut texts = vec![(NAME, draft.name.clone())];
    let kept = |place: usize| a.fields.get(Field::Form(place as u8));
    if languages_in(kept(LANGUAGES)) != draft.preferred_languages {
        texts.push((LANGUAGES, draft.preferred_languages.join(", ")));
    }
    for (place, size) in [
        (MOVIE_SIZE, draft.preferred_movie_size_gb),
        (EPISODE_SIZE, draft.preferred_episode_size_gb),
    ] {
        let text = kept(place);
        if text.is_empty() || size_in(text) != Some(size) {
            texts.push((place, size.to_string()));
        }
    }
    if let Some(rule) = rule {
        texts.push((RULE_NAME, rule.name.clone()));
        let boost = rule.action == Action::Boost;
        let number = if boost { rule.score } else { rule.minimum_remaining };
        let text = kept(RULE_NUMBER);
        if text.is_empty() || whole_in(text, !boost) != Some(number) {
            texts.push((RULE_NUMBER, number.to_string()));
        }
        let values = rule.conditions.iter().take(MAX_CONDITIONS).enumerate();
        texts.extend(values.map(|(at, one)| (CONDITIONS + at, one.value.clone())));
    }
    let tiers = draft.tiers.iter().take(MAX_TIERS).enumerate();
    texts.extend(tiers.map(|(at, tier)| (TIERS + at, tier.name.clone())));
    for (place, text) in texts {
        put(a, Field::Form(place as u8), text);
    }
}

/// What was written in a field becomes a part of the draft, once it can be read.
pub(super) fn edited(a: &mut Desktop, field: Field) {
    let text = a.fields.get(field).to_owned();
    let editor = &mut a.native_settings.usenet.editor;
    let place = match field {
        Field::SettingArea => {
            editor.preview = None;
            editor.preview_error = None;
            return;
        }
        Field::Form(place) => place as usize,
        _ => return,
    };
    let Some(draft) = &mut editor.draft else { return };
    let before = draft.clone();
    let rule = editor.open.and_then(|open| draft.rules.get_mut(open));
    match (place, rule) {
        (NAME, _) => draft.name = text,
        (LANGUAGES, _) => draft.preferred_languages = languages_in(&text),
        (MOVIE_SIZE, _) => {
            draft.preferred_movie_size_gb = size_in(&text).unwrap_or(draft.preferred_movie_size_gb);
        }
        (EPISODE_SIZE, _) => {
            draft.preferred_episode_size_gb = size_in(&text).unwrap_or(draft.preferred_episode_size_gb);
        }
        (RULE_NAME, Some(rule)) => rule.name = text,
        (RULE_NUMBER, Some(rule)) if rule.action == Action::Boost => {
            rule.score = whole_in(&text, false).unwrap_or(rule.score);
        }
        (RULE_NUMBER, Some(rule)) => {
            rule.minimum_remaining = whole_in(&text, true).unwrap_or(rule.minimum_remaining);
        }
        (CONDITIONS..TIERS, Some(rule)) => {
            if let Some(condition) = rule.conditions.get_mut(place - CONDITIONS) {
                condition.value = text;
            }
        }
        (TIERS.., _) => {
            if let Some(tier) = draft.tiers.get_mut(place - TIERS) {
                tier.name = text;
            }
        }
        _ => {}
    }
    if *draft != before {
        touched(editor);
    }
}
fn touched(editor: &mut Editor) {
    editor.dirty = true;
    editor.error = None;
    editor.preview = None;
}
fn edit(v: &mut Player, cx: &mut Context<Player>, change: impl FnOnce(&mut Profile)) {
    let a = v.app();
    let editor = &mut a.native_settings.usenet.editor;
    if let Some(draft) = &mut editor.draft {
        change(draft);
        touched(editor);
        write_fields(a);
    }
    cx.notify();
}
fn edit_rule(v: &mut Player, at: usize, cx: &mut Context<Player>, change: impl FnOnce(&mut Rule)) {
    edit(v, cx, |draft| {
        if let Some(rule) = draft.rules.get_mut(at) {
            change(rule);
        }
    });
}
/// Opens another rule, or closes the one that is open. Its number is written again, since the field
/// had the one of another rule.
fn expand(v: &mut Player, open: Option<usize>, cx: &mut Context<Player>) {
    let a = v.app();
    a.native_settings.usenet.editor.open = open;
    a.fields.get_mut(Field::Form(RULE_NUMBER as u8)).clear();
    write_fields(a);
    cx.notify();
}

fn save(v: &mut Player, cx: &mut Context<Player>) {
    let Some(profile) = v.app().native_settings.usenet.editor.draft.clone() else {
        return;
    };
    let saved = profile.clone();
    let put = move |config: &mut UsenetSourceConfiguration| {
        config.ranking.preset = StreamRankingPreset::Custom;
        config.ranking.custom = Some(profile);
    };
    let then = move |v: &mut Player, done: Result<()>, cx: &mut Context<Player>| {
        let editor = &mut v.app().native_settings.usenet.editor;
        match done {
            Ok(()) => {
                // Something may have been changed since.
                editor.dirty = editor.draft.as_ref() != Some(&saved);
                editor.error = None;
                v.app().notify(say(cx, "usenet_ranking_saved").to_owned());
            }
            Err(why) => editor.error = Some(worded(why, cx)),
        }
        cx.notify();
    };
    v.change_usenet(put, then, cx);
}
fn worded(why: String, cx: &gpui::App) -> String {
    if why.is_empty() {
        say(cx, "usenet_ranking_invalid").to_owned()
    } else {
        why
    }
}
fn discard(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let samples = a.fields.get(Field::SettingArea).to_owned();
    let editor = &mut a.native_settings.usenet.editor;
    editor.draft = None;
    editor.dirty = false;
    editor.error = None;
    editor.preview = None;
    start(a);
    *a.fields.get_mut(Field::SettingArea) = samples;
    cx.notify();
}
fn preview(v: &mut Player, cx: &mut Context<Player>) {
    let a = v.app();
    let samples = a.fields.get(Field::SettingArea).to_owned();
    let Some(data) = &a.data else { return };
    let editor = &mut a.native_settings.usenet.editor;
    let Some(draft) = editor.draft.clone() else { return };
    let kind = if editor.episodes { "series" } else { "movie" };
    (editor.preview, editor.preview_error) =
        match data.tracking().usenet().preview_ranking(draft, samples, kind) {
            Ok(sorted) => (Some(sorted), None),
            Err(why) => (None, Some(worded(why, cx))),
        };
    cx.notify();
}
fn copy(v: &mut Player, cx: &mut Context<Player>) {
    if let Some(draft) = &v.app().native_settings.usenet.editor.draft {
        cx.write_to_clipboard(ClipboardItem::new_string(editing::export_json(draft)));
        v.app().notify(say(cx, "usenet_ranking_copied").to_owned());
        cx.notify();
    }
}
fn paste(v: &mut Player, cx: &mut Context<Player>) {
    let text = cx
        .read_from_clipboard()
        .and_then(|found| found.text())
        .unwrap_or_default();
    let error = if text.trim().is_empty() {
        say(cx, "usenet_ranking_clipboard_empty").to_owned()
    } else {
        match editing::import_json(&text) {
            Ok(profile) => {
                v.app().native_settings.usenet.editor.open = None;
                edit(v, cx, |draft| *draft = profile);
                v.app().notify(say(cx, "usenet_ranking_imported").to_owned());
                return;
            }
            Err(why) => worded(why, cx),
        }
    };
    v.app().native_settings.usenet.editor.error = Some(error);
    cx.notify();
}

/// What can be chosen for something of the draft. `None` once that is gone.
fn chosen_in(a: &Desktop, title: &'static str, picks: impl FnOnce(&Profile) -> Option<Vec<Pick>>) -> Dialog {
    let draft = a.native_settings.usenet.editor.draft.as_ref();
    controls::one_of(title, draft.and_then(picks).unwrap_or_default())
}
/// Another key for a priority, or a new priority.
fn keys(at: Option<usize>, a: &Desktop, cx: &Context<Player>) -> Dialog {
    let title = if at.is_some() {
        "usenet_ranking_priorities"
    } else {
        "usenet_ranking_add_priority"
    };
    chosen_in(a, say(cx, title), |draft| {
        let mut free = unused(draft);
        let now = match at {
            Some(at) => {
                let now = draft.sort.get(at)?.key;
                free = KEYS
                    .into_iter()
                    .filter(|one| one.0 == now || free.contains(one))
                    .collect();
                Some(now)
            }
            None => free.first().map(|(key, _)| *key),
        };
        let pick = |(key, name): (Key, &str)| {
            Pick::new(say(cx, name), now == Some(key), move |v, cx| {
                edit(v, cx, |draft| match at {
                    Some(at) => {
                        if let Some(one) = draft.sort.get_mut(at) {
                            one.key = key;
                        }
                    }
                    None if draft.sort.iter().all(|one| one.key != key) => {
                        draft.sort.push(Priority::new(key));
                    }
                    None => {}
                })
            })
        };
        Some(free.into_iter().map(pick).collect())
    })
}
fn buckets(a: &Desktop, cx: &Context<Player>) -> Dialog {
    chosen_in(a, say(cx, "usenet_ranking_bucket"), |draft| {
        let now = draft.top_per_bucket;
        let pick = |count: i32| {
            let pick = Pick::new(count.to_string(), count == now, move |v, cx| {
                edit(v, cx, |draft| draft.top_per_bucket = count)
            });
            pick.about(if count == now {
                say(cx, "usenet_ranking_bucket_hint")
            } else {
                ""
            })
        };
        Some((0..=20).map(pick).collect())
    })
}
fn abouts(rule: usize, at: usize, a: &Desktop, cx: &Context<Player>) -> Dialog {
    chosen_in(a, say(cx, "usenet_ranking_condition_field"), |draft| {
        let now = draft.rules.get(rule)?.conditions.get(at)?.field;
        let pick = |(about, name): (About, &str)| {
            Pick::new(say(cx, name), now == about, move |v, cx| {
                edit_condition(v, rule, at, cx, |one| set_about(one, about))
            })
        };
        Some(ABOUT.into_iter().map(pick).collect())
    })
}
fn edit_condition(
    v: &mut Player,
    rule: usize,
    at: usize,
    cx: &mut Context<Player>,
    change: impl FnOnce(&mut Condition),
) {
    edit_rule(v, rule, cx, |rule| {
        if let Some(condition) = rule.conditions.get_mut(at) {
            change(condition);
        }
    });
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    let editor = &a.native_settings.usenet.editor;
    let Some(draft) = &editor.draft else { return p };
    p.child(profile(editor, draft, a, cx))
        .child(priorities(draft, a, cx))
        .child(tiers(draft, a, cx))
        .child(rules(editor, draft, a, cx))
        .child(previewed(editor, a, cx))
        .child(exchange(a, cx))
}

/// `EditorColumn`.
fn column() -> Div {
    div().px(px(20.)).py(px(12.)).flex().flex_col().gap(px(10.))
}
fn hint(key: &str, cx: &gpui::App) -> Div {
    small(say(cx, key), dialog::MUTED)
}
fn heading(key: &str, cx: &gpui::App) -> Div {
    words(14., 20.)
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .font_weight(FontWeight::MEDIUM)
        .child(say(cx, key))
}
fn said(text: String, ink: u32) -> Div {
    words(14., 20.).text_color(rgb(ink)).child(text)
}
/// The lines of a group, with a divider over each but the first.
fn grouped(lines: Vec<AnyElement>, a: &Desktop) -> Div {
    group(a).children(
        lines
            .into_iter()
            .enumerate()
            .map(|(at, line)| div().when(at > 0, |s| s.child(divider())).child(line)),
    )
}
/// The buttons that move something and take it out.
fn item_actions(
    id: &str,
    at: usize,
    count: usize,
    a: &Desktop,
    cx: &Context<Player>,
    step: impl Fn(bool, &mut Player, &mut Context<Player>) + Clone + 'static,
    remove: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> Div {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let (up, down) = (step.clone(), step);
    let button = |name: &str, key: &str| (format!("{id}-{name}-{at}"), say(cx, key));
    let (up_id, up_label) = button("up", "usenet_ranking_up");
    let (down_id, down_label) = button("down", "usenet_ranking_down");
    let (remove_id, remove_label) = button("remove", "usenet_ranking_remove");
    let danger = rgb(dialog::DANGER);
    div()
        .flex()
        .items_center()
        .child(text_button(up_id, up_label, accent, at > 0, cx, move |v, cx| {
            up(true, v, cx)
        }))
        .child(text_button(
            down_id,
            down_label,
            accent,
            at + 1 < count,
            cx,
            move |v, cx| down(false, v, cx),
        ))
        .child(div().flex_1())
        .child(text_button(remove_id, remove_label, danger, true, cx, remove))
}
fn add_line(button: Stateful<Div>) -> AnyElement {
    div()
        .px(px(12.))
        .py(px(4.))
        .flex()
        .child(button)
        .into_any_element()
}

fn profile(editor: &Editor, draft: &Profile, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let state = match &editor.error {
        Some(error) => Some(said(error.clone(), dialog::DANGER)),
        None => editor
            .dirty
            .then(|| said(say(cx, "usenet_ranking_draft").to_owned(), accent)),
    };
    let field = |place: usize, key: &str| written(place, say(cx, key), a, cx);
    let undo = editor.dirty.then(|| {
        let label = say(cx, "usenet_ranking_discard");
        div().flex().child(text_button(
            "usenet-discard",
            label,
            rgb(accent),
            true,
            cx,
            discard,
        ))
    });
    let column = column()
        .child(hint("usenet_ranking_intro", cx))
        .children(state)
        .child(pieces::primary_button(
            "usenet-sorting-save",
            say(cx, "usenet_save"),
            true,
            a,
            cx,
            save,
        ))
        .children(undo)
        .child(field(NAME, "usenet_ranking_name"))
        .child(field(LANGUAGES, "usenet_ranking_languages"))
        .child(hint("usenet_ranking_languages_hint", cx))
        .child(field(MOVIE_SIZE, "usenet_ranking_movie_size"))
        .child(field(EPISODE_SIZE, "usenet_ranking_episode_size"))
        .child(hint("usenet_ranking_size_hint", cx));
    let bucket = format!(
        "{} · {}",
        draft.top_per_bucket,
        say(cx, "usenet_ranking_bucket_hint")
    );
    let bucket = Row::open(
        "usenet-bucket",
        say(cx, "usenet_ranking_bucket"),
        bucket,
        |v, cx| v.ask_setting(buckets, cx),
    );
    let lines = vec![column.into_any_element(), line(bucket, false, true, a, cx)];
    titled(say(cx, "usenet_ranking_section_profile")).child(grouped(lines, a))
}

fn priorities(draft: &Profile, a: &Desktop, cx: &Context<Player>) -> Div {
    let mut lines = vec![
        column()
            .child(hint("usenet_ranking_priorities_hint", cx))
            .into_any_element(),
    ];
    let count = draft.sort.len();
    for (at, one) in draft.sort.iter().enumerate() {
        let title = format!("{}. {}", at + 1, say(cx, key_name(one.key)));
        let order = if one.descending {
            "usenet_ranking_descending"
        } else {
            "usenet_ranking_ascending"
        };
        let name = div()
            .id(("usenet-priority-key", at))
            .role(Role::Button)
            .aria_label(title.clone())
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .border_2()
            .border_color(gpui::rgba(0))
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| v.ask_setting(move |a, cx| keys(Some(at), a, cx), cx)))
            .child(words(16., 24.).font_weight(FontWeight::MEDIUM).child(title))
            .child(said(say(cx, order).to_owned(), dialog::MUTED));
        let button = |name: &str, key: &str, icon: &'static str, run| {
            icon_button(
                format!("usenet-priority-{name}-{at}"),
                say(cx, key),
                icon,
                run,
                cx,
            )
        };
        let turn = act(true, move |v, cx| {
            edit(v, cx, |draft| {
                if let Some(one) = draft.sort.get_mut(at) {
                    one.descending = !one.descending;
                }
            })
        });
        let step = |earlier| {
            move |v: &mut Player, cx: &mut Context<Player>| {
                edit(v, cx, |draft| moved(&mut draft.sort, at, earlier))
            }
        };
        let remove = act(true, move |v, cx| {
            edit(v, cx, |draft| without(&mut draft.sort, at))
        });
        let (up, down) = (act(at > 0, step(true)), act(at + 1 < count, step(false)));
        let row = div()
            .pl(px(18.))
            .pr(px(4.))
            .py(px(6.))
            .flex()
            .items_center()
            .child(name)
            .child(button(
                "order",
                "usenet_ranking_ascending",
                "material:roundedSwapVert",
                turn,
            ))
            .child(button("up", "usenet_ranking_up", "material:keyboardArrowUp", up))
            .child(button(
                "down",
                "usenet_ranking_down",
                "material:keyboardArrowDown",
                down,
            ))
            .child(button(
                "remove",
                "usenet_ranking_remove",
                "material:roundedClose",
                remove,
            ));
        lines.push(row.into_any_element());
    }
    if !unused(draft).is_empty() {
        let label = say(cx, "usenet_ranking_add_priority");
        lines.push(add_line(add_button(
            "usenet-add-priority",
            label,
            a,
            cx,
            |v, cx| v.ask_setting(|a, cx| keys(None, a, cx), cx),
        )));
    }
    titled(say(cx, "usenet_ranking_priorities")).child(grouped(lines, a))
}
fn key_name(key: Key) -> &'static str {
    KEYS.iter()
        .find(|(one, _)| *one == key)
        .map_or("", |(_, name)| name)
}

fn tiers(draft: &Profile, a: &Desktop, cx: &Context<Player>) -> Div {
    let mut lines = vec![
        column()
            .child(hint("usenet_ranking_tiers_hint", cx))
            .into_any_element(),
    ];
    let count = draft.tiers.len();
    for (at, tier) in draft.tiers.iter().take(MAX_TIERS).enumerate() {
        let resolution = |value: i32| {
            let label = if value == 2160 {
                "4K".to_owned()
            } else {
                format!("{value}p")
            };
            let chosen = tier.resolutions.contains(&value);
            chip(
                format!("usenet-tier-{at}-{value}"),
                label,
                chosen,
                a,
                cx,
                move |v, cx| edit_tier(v, at, cx, |tier| toggled(&mut tier.resolutions, value)),
            )
        };
        let quality = |(value, label): (Quality, &'static str)| {
            let chosen = tier.qualities.contains(&value);
            chip(
                format!("usenet-tier-{at}-{label}"),
                label,
                chosen,
                a,
                cx,
                move |v, cx| edit_tier(v, at, cx, |tier| toggled(&mut tier.qualities, value)),
            )
        };
        let name = format!("{}. {}", at + 1, say(cx, "usenet_ranking_tier_name"));
        let actions = item_actions(
            "usenet-tier",
            at,
            count,
            a,
            cx,
            move |earlier, v, cx| edit(v, cx, |draft| moved(&mut draft.tiers, at, earlier)),
            move |v, cx| edit(v, cx, |draft| without(&mut draft.tiers, at)),
        );
        let tier = column()
            .child(written(TIERS + at, &name, a, cx))
            .child(heading("usenet_ranking_resolutions", cx))
            .child(chips(RESOLUTIONS.map(resolution), 4.))
            .child(heading("usenet_ranking_qualities", cx))
            .child(chips(QUALITIES.map(quality), 4.))
            .child(actions);
        lines.push(tier.into_any_element());
    }
    if count < MAX_TIERS {
        let label = say(cx, "usenet_ranking_add_tier");
        lines.push(add_line(add_button("usenet-add-tier", label, a, cx, |v, cx| {
            let name = say(cx, "usenet_ranking_tier_name");
            edit(v, cx, |draft| add_tier(draft, name))
        })));
    }
    titled(say(cx, "usenet_ranking_tiers")).child(grouped(lines, a))
}
fn edit_tier(v: &mut Player, at: usize, cx: &mut Context<Player>, change: impl FnOnce(&mut Tier)) {
    edit(v, cx, |draft| {
        if let Some(tier) = draft.tiers.get_mut(at) {
            change(tier);
        }
    });
}

fn rules(editor: &Editor, draft: &Profile, a: &Desktop, cx: &Context<Player>) -> Div {
    let mut lines = vec![
        column()
            .child(hint("usenet_ranking_rules_hint", cx))
            .child(hint("usenet_ranking_values_hint", cx))
            .into_any_element(),
    ];
    let count = draft.rules.len();
    for (at, rule) in draft.rules.iter().enumerate() {
        let action = match rule.action {
            Action::Boost => {
                let score = rule.score.to_string();
                fill(cx, "usenet_ranking_score_value", &[Arg::Text(&score)])
            }
            Action::Exclude => say(cx, "usenet_ranking_exclude").to_owned(),
            Action::Require => say(cx, "usenet_ranking_require").to_owned(),
        };
        let about = if rule.enabled {
            action
        } else {
            format!("{action} · {}", say(cx, "usenet_ranking_disabled"))
        };
        let open = editor.open == Some(at);
        let id = format!("usenet-rule-{at}");
        let row = Row::open(id, rule.name.clone(), about, move |v, cx| {
            expand(v, (!open).then_some(at), cx)
        });
        let details = open.then(|| rule_details(at, count, rule, a, cx));
        let row = div().child(line(row, false, false, a, cx)).children(details);
        lines.push(row.into_any_element());
    }
    if count < MAX_RULES {
        let label = say(cx, "usenet_ranking_add_rule");
        lines.push(add_line(add_button("usenet-add-rule", label, a, cx, |v, cx| {
            let name = say(cx, "usenet_ranking_rule_name");
            edit(v, cx, |draft| add_rule(draft, name));
            let draft = v.app().native_settings.usenet.editor.draft.as_ref();
            let last = draft.and_then(|draft| draft.rules.len().checked_sub(1));
            expand(v, last, cx);
        })));
    }
    titled(say(cx, "usenet_ranking_rules")).child(grouped(lines, a))
}
fn rule_details(at: usize, count: usize, rule: &Rule, a: &Desktop, cx: &Context<Player>) -> Div {
    let action = |(action, key): (Action, &str)| {
        let id = format!("usenet-action-{key}");
        chip(id, say(cx, key), rule.action == action, a, cx, move |v, cx| {
            // The same field has the score, or how many have to stay.
            v.app().fields.get_mut(Field::Form(RULE_NUMBER as u8)).clear();
            edit(v, cx, |draft| set_action(draft, at, action))
        })
    };
    let boost = rule.action == Action::Boost;
    let number = if boost {
        "usenet_ranking_score"
    } else {
        "usenet_ranking_minimum"
    };
    let any = |any: bool, key: &str| {
        let id = format!("usenet-match-{any}");
        chip(id, say(cx, key), rule.match_any == any, a, cx, move |v, cx| {
            edit_rule(v, at, cx, |rule| rule.match_any = any)
        })
    };
    let on = say(cx, "usenet_ranking_enabled");
    let on = switch_line(
        "usenet-rule-enabled",
        on,
        rule.enabled,
        a,
        cx,
        move |on, v, cx| edit_rule(v, at, cx, |rule| rule.enabled = on),
    );
    let conditions = rule.conditions.iter().take(MAX_CONDITIONS).enumerate();
    let conditions = conditions.map(|(position, one)| condition(at, position, one, a, cx));
    let add = (rule.conditions.len() < MAX_CONDITIONS).then(|| {
        let label = say(cx, "usenet_ranking_add_condition");
        div()
            .flex()
            .child(add_button("usenet-add-condition", label, a, cx, move |v, cx| {
                edit_rule(v, at, cx, |rule| {
                    if rule.conditions.len() < MAX_CONDITIONS {
                        rule.conditions.push(Condition::default());
                    }
                })
            }))
    });
    let step = move |earlier: bool, v: &mut Player, cx: &mut Context<Player>| {
        edit(v, cx, |draft| moved(&mut draft.rules, at, earlier));
        let to = if earlier {
            at.saturating_sub(1)
        } else {
            (at + 1).min(count - 1)
        };
        expand(v, Some(to), cx);
    };
    let remove = move |v: &mut Player, cx: &mut Context<Player>| {
        v.app().native_settings.usenet.editor.open = None;
        edit(v, cx, |draft| without(&mut draft.rules, at));
    };
    column()
        .child(written(RULE_NAME, say(cx, "usenet_ranking_rule_name"), a, cx))
        .child(on)
        .child(heading("usenet_ranking_action", cx))
        .child(chips(ACTIONS.map(action), 4.))
        .child(written(RULE_NUMBER, say(cx, number), a, cx))
        .children((!boost).then(|| hint("usenet_ranking_minimum_hint", cx)))
        .child(chips(
            [any(false, "usenet_ranking_all"), any(true, "usenet_ranking_any")],
            4.,
        ))
        .children(conditions)
        .children(add)
        .child(item_actions("usenet-rule", at, count, a, cx, step, remove))
}
fn condition(rule: usize, at: usize, one: &Condition, a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let about = ABOUT.iter().find(|(about, _)| *about == one.field);
    let about = about.map_or("", |(_, key)| say(cx, key));
    let number = (at + 1).to_string();
    let title = fill(cx, "usenet_ranking_condition", &[Arg::Text(&number)]);
    let title = format!("{title} · {about}");
    let name = words(16., 24.)
        .id(("usenet-condition", at))
        .role(Role::Button)
        .aria_label(title.clone())
        .flex_1()
        .min_w_0()
        .around(6.)
        .rounded(px(8.))
        .border_2()
        .border_color(gpui::rgba(0))
        .text_color(accent)
        .font_weight(FontWeight::MEDIUM)
        .reach(cx)
        .cursor_pointer()
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| v.ask_setting(move |a, cx| abouts(rule, at, a, cx), cx)))
        .child(title);
    let remove = act(true, move |v, cx| {
        edit_rule(v, rule, cx, |rule| without(&mut rule.conditions, at))
    });
    let label = say(cx, "usenet_ranking_remove");
    let remove = icon_button(
        format!("usenet-condition-remove-{at}"),
        label,
        "material:roundedClose",
        remove,
        cx,
    );
    let operator = |operator: Operator| {
        let key = operator_key(operator);
        let id = format!("usenet-condition-{at}-{key}");
        chip(id, say(cx, key), one.operator == operator, a, cx, move |v, cx| {
            edit_condition(v, rule, at, cx, |one| one.operator = operator)
        })
    };
    div()
        .pt(px(4.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().flex().items_center().child(name).child(remove))
        .child(chips(operators(one.field).map(operator), 4.))
        .child(written(CONDITIONS + at, say(cx, "usenet_ranking_value"), a, cx))
}

fn previewed(editor: &Editor, a: &Desktop, cx: &Context<Player>) -> Div {
    let kind = |episodes: bool, key: &str| {
        let id = format!("usenet-preview-{episodes}");
        chip(
            id,
            say(cx, key),
            editor.episodes == episodes,
            a,
            cx,
            move |v, cx| {
                let editor = &mut v.app().native_settings.usenet.editor;
                editor.episodes = episodes;
                editor.preview = None;
                cx.notify();
            },
        )
    };
    let label = say(cx, "usenet_ranking_samples");
    let samples = controls::text_box("usenet-samples", label, (128., 260.), a, cx)
        .rounded(px(16.))
        .font_family(MONOSPACE)
        .text_size(px(12. * dialog::SCALE))
        .line_height(px(16. * dialog::SCALE));
    let run = pieces::primary_button(
        "usenet-preview",
        say(cx, "usenet_ranking_preview"),
        true,
        a,
        cx,
        preview,
    );
    let error = editor.preview_error.clone();
    let column = column()
        .child(hint("usenet_ranking_preview_hint", cx))
        .child(heading("usenet_ranking_field_media", cx))
        .child(chips(
            [
                kind(false, "usenet_ranking_movies"),
                kind(true, "usenet_ranking_episodes"),
            ],
            4.,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(small(label, dialog::MUTED))
                .child(samples),
        )
        .child(run)
        .children(error.map(|error| said(error, dialog::DANGER)))
        .children(editor.preview.as_ref().map(|preview| sorted(preview, cx)));
    let lines = vec![column.into_any_element()];
    titled(say(cx, "usenet_ranking_preview")).child(grouped(lines, a))
}
#[cfg(windows)]
const MONOSPACE: &str = "Consolas";
#[cfg(target_os = "macos")]
const MONOSPACE: &str = "Menlo";
#[cfg(not(any(windows, target_os = "macos")))]
const MONOSPACE: &str = "monospace";

fn sorted(preview: &RankingPreview, cx: &gpui::App) -> Div {
    let count = |key: &str, count: usize| {
        let count = count.to_string();
        small(fill(cx, key, &[Arg::Text(&count)]), dialog::MUTED)
    };
    let row = |(at, row): (usize, &editing::RankingPreviewRow)| {
        let score = row.score.to_string();
        let mut about = vec![
            row.tier
                .clone()
                .unwrap_or_else(|| say(cx, "usenet_ranking_unmatched").to_owned()),
            fill(cx, "usenet_ranking_score_value", &[Arg::Text(&score)]),
        ];
        about.extend(row.overflow.then(|| say(cx, "usenet_ranking_more").to_owned()));
        let matches = (!row.matches.is_empty()).then(|| small(row.matches.join(" · "), dialog::MUTED));
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(words(14., 20.).font_weight(FontWeight::MEDIUM).child(format!(
                "{}. {}",
                at + 1,
                row.title
            )))
            .child(small(about.join(" · "), dialog::MUTED))
            .children(matches)
    };
    let excluded = &preview.excluded;
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(count("usenet_ranking_preview_count", preview.results.len()))
        .children(preview.results.iter().enumerate().map(row))
        .when(!excluded.is_empty(), |s| {
            s.child(count("usenet_ranking_excluded", excluded.len()))
                .children(excluded.iter().map(|title| small(title.clone(), dialog::MUTED)))
        })
}

fn exchange(a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = rgb(shell::colors(a).secondary.to_rgb_u32());
    let buttons = div()
        .flex()
        .gap(px(8.))
        .child(text_button(
            "usenet-copy",
            say(cx, "usenet_ranking_export"),
            accent,
            true,
            cx,
            copy,
        ))
        .child(text_button(
            "usenet-paste",
            say(cx, "usenet_ranking_import"),
            accent,
            true,
            cx,
            paste,
        ));
    let column = column()
        .child(hint("usenet_ranking_import_hint", cx))
        .child(buttons);
    let lines = vec![column.into_any_element()];
    titled(say(cx, "usenet_ranking_import_export")).child(grouped(lines, a))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nuvio_engines::usenet::ranking::profile::StreamRankingSettings;

    fn draft() -> Profile {
        editing::starting_draft(&StreamRankingSettings::default(), UsenetSort::Quality)
    }

    #[test]
    fn a_text_is_read_like_the_release_reads_it() {
        assert_eq!(languages_in("EN, ja,, "), ["en", "ja"]);
        assert_eq!(size_in(""), Some(0.));
        assert_eq!(size_in("1,5"), Some(1.5));
        assert_eq!(size_in("1."), Some(1.));
        assert_eq!(size_in("-1"), None);
        assert_eq!(size_in("inf"), None);
        assert_eq!(whole_in(" 12 ", false), Some(12));
        assert_eq!(whole_in("-12", false), Some(-12));
        assert_eq!(whole_in("-12", true), None);
        assert_eq!(whole_in("1.5", false), None);
    }

    #[test]
    fn tiers_and_rules_bring_the_priority_that_sorts_them() {
        let mut profile = draft();
        profile
            .sort
            .retain(|one| !matches!(one.key, Key::Tier | Key::Score));
        add_tier(&mut profile, "Tier");
        assert_eq!(profile.sort[0].key, Key::Tier);
        add_rule(&mut profile, "Rule");
        assert_eq!(profile.sort[1].key, Key::Score);
        let sorted = profile.sort.clone();
        set_action(&mut profile, 0, Action::Exclude);
        set_action(&mut profile, 0, Action::Boost);
        assert_eq!(profile.sort, sorted);
        for _ in 0..MAX_RULES + 5 {
            add_rule(&mut profile, "Rule");
            add_tier(&mut profile, "Tier");
        }
        assert_eq!((profile.rules.len(), profile.tiers.len()), (MAX_RULES, MAX_TIERS));
        assert_eq!(unused(&profile).len(), KEYS.len() - profile.sort.len());
    }

    #[test]
    fn another_field_starts_with_a_value_that_fits_it() {
        let mut one = Condition::default();
        one.value = "WEB".into();
        set_about(&mut one, About::Title);
        assert_eq!(one.value, "WEB");
        set_about(&mut one, About::SizeGb);
        assert_eq!((one.operator, one.value.as_str()), (Operator::AtLeast, "0"));
        set_about(&mut one, About::Codec);
        assert_eq!((one.operator, one.value.as_str()), (Operator::Is, ""));
        for (about, _) in ABOUT {
            set_about(&mut one, about);
            assert!(operators(about).contains(&one.operator));
        }
    }

    #[test]
    fn the_lines_to_try_it_with_are_read() {
        let samples = editing::parse_samples(SAMPLES).unwrap();
        assert_eq!(samples.len(), 6);
        assert_eq!(samples[4].size_gb, Some(4.));
    }
}
