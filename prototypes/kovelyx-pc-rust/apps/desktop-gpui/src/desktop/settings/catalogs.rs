//! The release's distinct Catalogs settings surface. All commits use the exact
//! rendered, profile-bound snapshot. Drag payloads never contain URLs or secrets.
use super::Reach;
use super::activate_key;
use super::dialog::{self, words};
use crate::desktop::{Desktop, Field, Page, Player, shell, view::row};
use crate::locale::tr;
use crate::locale_format::{Arg, text};
use crate::services::catalog_settings::{Edit, Row, Snapshot};
use futures::FutureExt;
use gpui::{
    Div, FontWeight, KeyDownEvent, Render, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb,
    rgba,
};
use std::{rc::Rc, sync::Arc, time::Duration};

pub(in crate::desktop) const ROUTE: &str = "Catalogs";
#[path = "catalog_writer.rs"]
mod writer;
use writer::Event;
pub(in crate::desktop) use writer::WriteLane;
// Native fixtures observe actual painted bounds, never assume screen coordinates.
#[cfg(test)]
thread_local! {
    static HIT_BOUNDS: std::cell::RefCell<std::collections::BTreeMap<String,gpui::Bounds<gpui::Pixels>>>=Default::default();
}
#[cfg(test)]
#[allow(dead_code)]
pub(in crate::desktop) fn observed_bounds(key: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    HIT_BOUNDS.with_borrow(|m| m.get(key).copied())
}
#[cfg(test)]
#[allow(dead_code)]
pub(in crate::desktop) fn clear_observed_bounds() {
    HIT_BOUNDS.with_borrow_mut(|m| m.clear());
}
#[cfg(test)]
fn probe(control: Stateful<Div>, key: String) -> Stateful<Div> {
    control.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |bounds, _, _, _| {
                HIT_BOUNDS.with_borrow_mut(|m| {
                    m.insert(key.clone(), bounds);
                });
            },
        )
        .absolute()
        .inset_0(),
    )
}

fn count(n: usize) -> Arg<'static> {
    Arg::Number(i32::try_from(n).unwrap_or(i32::MAX))
}

fn media_type<'a>(kind: &'a str, cx: &gpui::App) -> &'a str {
    match kind {
        "movie" => tr(cx, "media_movies", "Movies"),
        "series" => tr(cx, "media_series", "Series"),
        "anime" => tr(cx, "media_anime", "Anime"),
        "channel" => tr(cx, "media_channels", "Channels"),
        "tv" => tr(cx, "media_tv", "TV"),
        _ => kind,
    }
}

fn display_title(entry: &Row, cx: &gpui::App) -> String {
    if !entry.custom_title.trim().is_empty() {
        return entry.custom_title.clone();
    }
    default_title(entry, cx)
}
fn default_title(entry: &Row, cx: &gpui::App) -> String {
    let d = &entry.definition;
    match d.media_type.as_deref() {
        Some(kind) => text(
            cx,
            "home_catalog_default_title",
            "%1$s - %2$s",
            &[Arg::Text(&d.name), Arg::Text(media_type(kind, cx))],
        ),
        None => d.name.clone(),
    }
}

fn subtitle(entry: &Row, cx: &gpui::App) -> String {
    let d = &entry.definition;
    if let Some(n) = d.collection_folders {
        let folders = text(cx, "collections_folder_count", "%1$d folders", &[count(n)]);
        text(
            cx,
            "settings_homescreen_collection_with_addon",
            "Collection • %1$s",
            &[Arg::Text(&folders)],
        )
    } else {
        d.addon_name.clone()
    }
}

fn status(entry: &Row, cx: &gpui::App) -> String {
    let visible = if entry.enabled {
        tr(cx, "settings_homescreen_visible", "Visible")
    } else {
        tr(cx, "settings_homescreen_hidden", "Hidden")
    };
    let label = if entry.definition.collection() {
        entry
            .definition
            .pinned
            .then(|| tr(cx, "settings_homescreen_pinned_to_top", "Pinned to top"))
    } else {
        Some(if entry.hero {
            tr(cx, "settings_homescreen_hero_source", "Hero source")
        } else {
            tr(cx, "settings_homescreen_not_in_hero", "Not in hero")
        })
    };
    label.map_or_else(|| visible.to_owned(), |label| format!("{visible} • {label}"))
}

fn switch(
    id: impl Into<SharedString>,
    label: String,
    on: bool,
    app: &Desktop,
    cx: &gpui::Context<Player>,
    handler: impl Fn(&mut Player, &mut gpui::Context<Player>) + 'static,
) -> Stateful<Div> {
    #[cfg(test)]
    let probe_key = format!("switch:{label}");
    let control = super::pieces::lone_switch(id, label, on, app, cx, handler);
    #[cfg(test)]
    let control = probe(control, probe_key);
    control
}

#[derive(Clone)]
struct Drag {
    revision: Arc<()>,
    gesture: Arc<()>,
    source: String,
    title: String,
}
#[derive(Clone)]
pub(in crate::desktop) struct DragSession {
    gesture: Arc<()>,
    revision: Arc<()>,
    compact: bool,
}
pub(in crate::desktop) fn drag_scroll_pane(
    pane: Stateful<Div>,
    app: &Desktop,
    cx: &gpui::Context<Player>,
) -> Stateful<Div> {
    let pane = pane
        .track_scroll(&app.native_settings.catalog_scroll)
        .restrict_scroll_to_axis();
    let Some(active) = &app.native_settings.catalog_drag else {
        return pane;
    };
    let gesture = active.gesture.clone();
    let weak = cx.weak_entity();
    // Window capture observes release even outside the content pane. This
    // disarms the old timer before an unrelated later drag can start. The
    // canvas has no hitbox and does not change content geometry.
    pane.relative().child(
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let gesture = gesture.clone();
                let weak = weak.clone();
                window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase == gpui::DispatchPhase::Capture && event.button == gpui::MouseButton::Left {
                        let _ = weak.update(cx, |v, cx| v.end_catalog_drag(&gesture, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0(),
    )
}
fn edge_delta(point: gpui::Point<gpui::Pixels>, bounds: gpui::Bounds<gpui::Pixels>) -> f32 {
    let height = f32::from(bounds.size.height);
    if height <= 0.
        || point.x < bounds.left()
        || point.x > bounds.right()
        || point.y < bounds.top()
        || point.y > bounds.bottom()
    {
        return 0.;
    }
    let band = (height / 4.).clamp(1., 64.);
    let top = f32::from(point.y - bounds.top());
    let bottom = f32::from(bounds.bottom() - point.y);
    // Up to 18 logical px per 16ms; zero away from the actual pane edges.
    if top < band {
        18. * (1. - top / band)
    } else if bottom < band {
        -18. * (1. - bottom / band)
    } else {
        0.
    }
}
struct DragPreview(String);
impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .rounded(px(8.))
            .bg(rgb(0x383838))
            .text_color(rgb(0xf5f5f5))
            .px_3()
            .py_2()
            .child(self.0.clone())
    }
}

fn movable(snapshot: &Snapshot, key: &str) -> bool {
    snapshot.projection.rows.iter().any(|r| {
        r.definition.key == key
            && !r.definition.pinned
            && (!snapshot.projection.follow || r.definition.collection())
    })
}

fn can_drop(snapshot: &Snapshot, source: &Drag, target: &str) -> bool {
    snapshot.matches_revision(&source.revision)
        && source.source != target
        && movable(snapshot, &source.source)
        && snapshot
            .projection
            .rows
            .iter()
            .any(|r| r.definition.key == target && !r.definition.pinned)
}

fn drag_handle(entry: &Row, snapshot: &Snapshot, cx: &gpui::Context<Player>) -> Stateful<Div> {
    let key = entry.definition.key.clone();
    let drag = Drag {
        revision: snapshot.revision(),
        gesture: Arc::new(()),
        source: key.clone(),
        title: display_title(entry, cx),
    };
    let expected = snapshot.clone();
    let weak = cx.weak_entity();
    let label = format!(
        "{}: {}",
        tr(cx, "settings_homescreen_reorder", "Reorder"),
        drag.title
    );
    #[cfg(test)]
    let probe_key = format!("drag:{key}");
    let control = div()
        .id(SharedString::from(format!("catalog-drag:{key}")))
        .role(Role::Button)
        .aria_label(label)
        .aria_description("Use Up or Down to reorder.")
        .reach(cx)
        .cursor_move()
        .size(px(48.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .hover(|s| s.bg(rgba(dialog::MUTED << 8 | 20)))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .child(glyph("material:dragHandle"))
        .on_drag(drag, move |drag: &Drag, _, window, cx| {
            let _ = weak.update(cx, |v, cx| v.begin_catalog_drag(drag, window, cx));
            cx.new(|_| DragPreview(drag.title.clone()))
        })
        .on_key_down(cx.listener(move |v, event: &KeyDownEvent, _, cx| {
            if event.is_held || event.keystroke.modifiers.modified() {
                return;
            }
            let earlier = match event.keystroke.key.as_str() {
                "up" => true,
                "down" => false,
                _ => return,
            };
            cx.stop_propagation();
            v.edit_catalog_settings(
                expected.clone(),
                Edit::Step {
                    source: key.clone(),
                    earlier,
                },
                cx,
            );
        }));
    #[cfg(test)]
    let control = probe(control, probe_key);
    control
}

fn glyph(path: &'static str) -> gpui::Svg {
    let glyph = gpui::svg().path(path).size(px(24.));
    glyph.text_color(rgb(dialog::MUTED))
}
fn pin(entry: &Row, cx: &gpui::Context<Player>) -> Stateful<Div> {
    let message = tr(
        cx,
        "settings_homescreen_pin_to_move_toast",
        "Unpin this collection to move it.",
    );
    div()
        .id(SharedString::from(format!(
            "catalog-pin:{}",
            entry.definition.key
        )))
        .role(Role::Button)
        .aria_label(tr(cx, "settings_homescreen_pinned", "Pinned"))
        .reach(cx)
        .size(px(48.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .child(glyph("material:lock"))
        .on_click(cx.listener(move |v, _, _, cx| {
            v.app().notice = Some(message.into());
            cx.notify();
        }))
        .on_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| {
            if activate_key(e) {
                cx.stop_propagation();
                v.app().notice = Some(message.into());
                cx.notify();
            }
        }))
}

fn catalog_row(entry: &Row, snapshot: &Snapshot, app: &Desktop, cx: &gpui::Context<Player>) -> Stateful<Div> {
    let key = entry.definition.key.clone();
    #[cfg(test)]
    let probe_key = format!("row:{key}");
    let expanded =
        !entry.definition.collection() && app.native_settings.home_display_editor.as_ref() == Some(&key);
    let title = if expanded {
        let draft = app.fields.home_display_name.trim();
        if draft.is_empty() {
            default_title(entry, cx)
        } else if draft.chars().count() <= 80 && !draft.chars().any(char::is_control) {
            draft.to_owned()
        } else {
            display_title(entry, cx)
        }
    } else {
        display_title(entry, cx)
    };
    let ink = rgb(dialog::MUTED);
    let lines = |frame: Stateful<Div>| {
        frame
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .child(
                words(15., 22.)
                    .line_clamp(2)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone()),
            )
            .child(words(14., 20.).text_color(ink).child(subtitle(entry, cx)))
            .child(words(12., 16.).text_color(ink).child(status(entry, cx)))
    };
    let mut leading = div().flex_1().min_w_0().pr(px(12.));
    if entry.definition.collection() {
        let id = SharedString::from(format!("catalog-title:{key}"));
        leading = leading.child(lines(div().id(id)));
    } else {
        let edit_key = key.clone();
        let initial = entry.custom_title.clone();
        let edit_snapshot = snapshot.clone();
        let edit_action = move |v: &mut Player, cx: &mut gpui::Context<Player>| {
            v.toggle_catalog_name(edit_snapshot.clone(), edit_key.clone(), initial.clone(), cx)
        };
        let keyboard = Rc::new(edit_action);
        let click = keyboard.clone();
        let title_control = div()
            .id(SharedString::from(format!("catalog-title:{key}")))
            .role(Role::Button)
            .aria_label(format!(
                "{}: {title}",
                tr(cx, "settings_homescreen_display_name", "Display Name")
            ))
            .reach(cx)
            .cursor_pointer()
            .rounded(px(12.))
            .focus_visible(|s| s.bg(rgba(0xffffff14)))
            .on_click(cx.listener(move |v, _, _, cx| click(v, cx)))
            .on_key_down(cx.listener(move |v, e: &KeyDownEvent, _, cx| {
                if activate_key(e) {
                    cx.stop_propagation();
                    keyboard(v, cx);
                }
            }));
        let title_control = lines(title_control);
        #[cfg(test)]
        let title_control = probe(title_control, format!("title:{key}"));
        leading = leading.child(title_control);
    }
    let toggle_key = key.clone();
    let toggle_snapshot = snapshot.clone();
    let enabled = !entry.enabled;
    let trailing = switch(
        SharedString::from(format!("catalog-switch:{key}")),
        title,
        entry.enabled,
        app,
        cx,
        move |v, cx| {
            v.edit_catalog_settings(
                toggle_snapshot.clone(),
                Edit::Enabled(toggle_key.clone(), enabled),
                cx,
            )
        },
    );
    #[cfg(test)]
    let trailing = probe(trailing, format!("visibility:{key}"));
    let mut controls = row().gap(px(8.)).flex_none().child(trailing);
    if entry.definition.pinned {
        controls = controls.child(pin(entry, cx));
    } else if movable(snapshot, &key) {
        controls = controls.child(drag_handle(entry, snapshot, cx));
    }
    let mut surface = div()
        .id(SharedString::from(format!("catalog-row:{key}")))
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .border_2()
        .border_dashed()
        .border_color(rgba(0))
        .child(
            row()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .child(leading)
                .child(controls),
        );
    if expanded {
        let placeholder = default_title(entry, cx);
        let label = tr(cx, "settings_homescreen_display_name", "Display Name");
        surface = surface.child(super::controls::outlined(
            Field::HomeDisplayName,
            "catalog-display-name",
            label,
            &placeholder,
            app,
            cx,
        ));
    }
    if !entry.definition.pinned {
        surface = drop_target(surface, snapshot, key, app, cx);
    }
    #[cfg(test)]
    let surface = probe(surface, probe_key);
    surface
}

fn drop_target(
    surface: Stateful<Div>,
    snapshot: &Snapshot,
    target: String,
    app: &Desktop,
    cx: &gpui::Context<Player>,
) -> Stateful<Div> {
    let current = snapshot.clone();
    let predicate_target = target.clone();
    let predicate_snapshot = snapshot.clone();
    let highlight_target = target.clone();
    let highlight_snapshot = snapshot.clone();
    let accent = rgb(shell::colors(app).secondary.to_rgb_u32());
    surface
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<Drag>()
                .is_some_and(|drag| can_drop(&predicate_snapshot, drag, &predicate_target))
        })
        .drag_over::<Drag>(move |s, drag, _, _| {
            if can_drop(&highlight_snapshot, drag, &highlight_target) {
                s.border_color(accent)
            } else {
                s
            }
        })
        .on_drop(cx.listener(move |v, drag: &Drag, _, cx| {
            if can_drop(&current, drag, &target) {
                v.end_catalog_drag(&drag.gesture, cx);
                v.edit_catalog_settings(
                    current.clone(),
                    Edit::Move {
                        source: drag.source.clone(),
                        target: target.clone(),
                    },
                    cx,
                );
            }
        }))
}
fn compact_block(
    rows: &[Row],
    snapshot: &Snapshot,
    app: &Desktop,
    cx: &gpui::Context<Player>,
) -> Stateful<Div> {
    let first = &rows[0].definition;
    let key = first.key.clone();
    let control = div()
        .id(SharedString::from(format!("catalog-block:{key}")))
        .px(px(18.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .border_2()
        .border_dashed()
        .border_color(rgba(0))
        .child(
            words(15., 22.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(first.addon_name.clone()),
        )
        .child(
            words(14., 20.)
                .text_color(rgb(dialog::MUTED))
                .child(crate::locale_format::plural(
                    cx,
                    [
                        "settings_homescreen_addon_catalog_count.one",
                        "settings_homescreen_addon_catalog_count.other",
                    ],
                    ["%1$d catalog", "%1$d catalogs"],
                    rows.len() as i32,
                )),
        );
    let control = drop_target(control, snapshot, key.clone(), app, cx);
    #[cfg(test)]
    let control = probe(control, format!("block:{key}"));
    control
}
/// Whether a page has the list of the catalogs on it.
pub(super) fn on(page: &str) -> bool {
    matches!(page, ROUTE | "Home Layout")
}
fn shown(app: &Desktop) -> Option<&Snapshot> {
    let snapshot = app.native_settings.catalogs.as_ref()?;
    let data = app.data.as_ref()?;
    snapshot.bound(data).then_some(snapshot)
}

pub(in crate::desktop) fn screen(p: Div, app: &Desktop, cx: &gpui::Context<Player>) -> Div {
    listed(p.children(counted(app, cx)), app, cx)
}

/// How many of the catalogs are shown.
pub(super) fn counted(app: &Desktop, cx: &gpui::Context<Player>) -> Option<Div> {
    let rows = &shown(app)?.projection.rows;
    let enabled = rows.iter().filter(|r| r.enabled).count();
    let hero = rows.iter().filter(|r| r.hero).count();
    let summary = text(
        cx,
        "settings_homescreen_summary",
        "%1$d of %2$d visible • %3$d hero sources",
        &[count(enabled), count(rows.len()), count(hero)],
    );
    Some(super::pieces::summary(
        tr(cx, "settings_homescreen_keep_home_focused", "Keep Home focused"),
        summary,
        tr(
            cx,
            "settings_homescreen_summary_hint",
            "Choose which catalogs appear on Home and in the hero.",
        ),
        app,
    ))
}

/// The catalogs and collections in their order.
pub(super) fn listed(p: Div, app: &Desktop, cx: &gpui::Context<Player>) -> Div {
    let Some(snapshot) = shown(app) else { return p };
    let rows = &snapshot.projection.rows;
    if rows.is_empty() {
        if snapshot.pending() {
            return p;
        }
        if snapshot.unavailable() {
            return p.child(super::pieces::nothing(
                tr(
                    cx,
                    "settings_homescreen_load_failed_title",
                    "Catalogs could not be loaded",
                ),
                "Review the enabled addon in Addons and refresh it there.",
                app,
            ));
        }
        return p.child(super::pieces::nothing(
            tr(cx, "settings_homescreen_empty_title", "No catalogs available"),
            tr(
                cx,
                "settings_homescreen_empty_message",
                "Install an addon with a catalog to show it on Home.",
            ),
            app,
        ));
    }
    let collections = rows.iter().filter(|r| r.definition.collection()).count();
    let title = if collections == rows.len() {
        tr(cx, "settings_homescreen_section_collections", "Collections")
    } else if collections > 0 {
        tr(
            cx,
            "settings_homescreen_section_catalogs_collections",
            "Catalogs & collections",
        )
    } else {
        tr(cx, "settings_homescreen_section_catalogs", "Catalogs")
    };
    let reset = snapshot.clone();
    let reset = super::pieces::action(
        "catalog-reset",
        tr(cx, "action_reset", "Reset"),
        app,
        cx,
        move |v, cx| v.edit_catalog_settings(reset.clone(), Edit::Reset, cx),
    );
    let follow_snapshot = snapshot.clone();
    let follow = super::controls::Row::switch(
        "catalog-follow",
        tr(
            cx,
            "settings_homescreen_follow_addons_order",
            "Follow addons order",
        ),
        tr(
            cx,
            "settings_homescreen_follow_addons_order_description",
            "Keep catalogs in installed addon order.",
        ),
        snapshot.projection.follow,
        move |on, v, cx| v.edit_catalog_settings(follow_snapshot.clone(), Edit::Follow(on), cx),
    );
    let mut list = super::controls::group(app);
    let compact = app
        .native_settings
        .catalog_drag
        .as_ref()
        .is_some_and(|d| d.compact && snapshot.matches_revision(&d.revision));
    let mut i = 0;
    while i < rows.len() {
        if i > 0 {
            list = list.child(super::controls::divider());
        }
        if compact && let Some(owner) = rows[i].definition.addon_group {
            let end = (i + 1..rows.len())
                .find(|&j| rows[j].definition.addon_group != Some(owner))
                .unwrap_or(rows.len());
            list = list.child(compact_block(&rows[i..end], snapshot, app, cx));
            i = end;
        } else {
            list = list.child(catalog_row(&rows[i], snapshot, app, cx));
            i += 1;
        }
    }
    let follow = super::controls::card(vec![follow], app, cx);
    p.child(super::pieces::headed(title, Some(reset)).child(follow))
        .child(list)
}

pub(in crate::desktop) fn load(view: &mut Player, cx: &mut gpui::Context<Player>) {
    let a = view.app();
    let Some(data) = a.data.clone() else {
        return;
    };
    a.native_settings.catalog_drag = None;
    a.native_settings.catalog_scroll = gpui::ScrollHandle::new();
    if let Some(state) = a
        .native_settings
        .catalog_writer
        .as_ref()
        .and_then(|lane| lane.state().ok())
        && state.running
        && !state.failed
        && state.snapshot.bound(&data)
    {
        // A quick Back→Catalogs while an accepted text edit is being committed
        // reuses the same serial lane rather than racing a fresh writer.
        a.native_settings.catalogs = Some(state.snapshot);
        a.native_settings.catalog_writer_seen = state.sequence;
        cx.notify();
        return;
    }
    a.native_settings.catalogs = None;
    a.native_settings.catalog_writer = None;
    a.native_settings.catalog_writer_seen = 0;
    view.job(
        async move { data.native_catalog_settings() },
        cx,
        |v, snapshot, cx| {
            let a = v.app();
            if matches!(&a.page, Page::Setting(page) if on(page))
                && a.data.as_ref().is_some_and(|d| snapshot.bound(d))
            {
                a.native_settings.catalog_writer = Some(WriteLane::new(snapshot.clone()));
                a.native_settings.catalogs = Some(snapshot);
                a.native_settings.catalog_writer_seen = 0;
                cx.notify();
            }
        },
    );
}

fn current(a: &Desktop, expected: &Snapshot) -> bool {
    !a.loading
        && matches!(&a.page, Page::Setting(page) if on(page))
        && a.data.as_ref().is_some_and(|d| expected.bound(d))
        && a.native_settings
            .catalogs
            .as_ref()
            .is_some_and(|s| s.same_revision(expected))
}

impl Player {
    fn begin_catalog_drag(&mut self, drag: &Drag, window: &mut Window, cx: &mut gpui::Context<Self>) {
        let app = self.app();
        let Some(snapshot) = app.native_settings.catalogs.as_ref() else {
            return;
        };
        if !current(app, snapshot)
            || !snapshot.matches_revision(&drag.revision)
            || !movable(snapshot, &drag.source)
        {
            return;
        }
        let compact = snapshot.projection.follow
            && snapshot
                .projection
                .rows
                .iter()
                .any(|r| r.definition.key == drag.source && r.definition.collection());
        if app
            .native_settings
            .catalog_drag
            .as_ref()
            .is_some_and(|d| Arc::ptr_eq(&d.gesture, &drag.gesture))
        {
            return;
        }
        let gesture = drag.gesture.clone();
        app.native_settings.catalog_drag = Some(DragSession {
            gesture: gesture.clone(),
            revision: drag.revision.clone(),
            compact,
        });
        let weak = cx.weak_entity();
        let timer = cx.background_executor().clone();
        window
            .spawn(cx, async move |cx| {
                loop {
                    timer.timer(Duration::from_millis(16)).await;
                    let alive = cx
                        .update(|window, cx| {
                            weak.update(cx, |v, cx| v.catalog_drag_tick(&gesture, window, cx))
                                .unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        cx.notify();
    }
    fn end_catalog_drag(&mut self, gesture: &Arc<()>, cx: &mut gpui::Context<Self>) {
        let a = self.app();
        if a.native_settings
            .catalog_drag
            .as_ref()
            .is_some_and(|d| Arc::ptr_eq(&d.gesture, gesture))
        {
            a.native_settings.catalog_drag = None;
            cx.notify();
        }
    }
    fn catalog_drag_tick(
        &mut self,
        gesture: &Arc<()>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> bool {
        let Some(app) = self.desktop.as_mut() else {
            return false;
        };
        let Some(drag) = app.native_settings.catalog_drag.as_ref() else {
            return false;
        };
        if !Arc::ptr_eq(&drag.gesture, gesture) {
            return false;
        }
        if !cx.has_active_drag()
            || !matches!(&app.page, Page::Setting(page) if on(page))
            || !app.native_settings.catalogs.as_ref().is_some_and(|s| {
                s.matches_revision(&drag.revision) && app.data.as_ref().is_some_and(|d| s.bound(d))
            })
        {
            app.native_settings.catalog_drag = None;
            cx.notify();
            return false;
        }
        let scroll = &app.native_settings.catalog_scroll;
        let delta = edge_delta(window.mouse_position(), scroll.bounds());
        let mut offset = scroll.offset();
        let y = (offset.y + px(delta)).clamp(-scroll.max_offset().y, px(0.));
        if y != offset.y {
            offset.y = y;
            scroll.set_offset(offset);
            window.refresh();
        }
        true
    }

    fn edit_catalog_settings(&mut self, expected: Snapshot, change: Edit, cx: &mut gpui::Context<Self>) {
        let app = self.app();
        if !current(app, &expected) {
            return;
        }
        let Some(data) = app.data.clone() else {
            return;
        };
        let Some(lane) = app.native_settings.catalog_writer.clone() else {
            return;
        };
        if !lane.state().is_ok_and(|state| state.snapshot.bound(&data)) {
            return;
        }
        let reset = matches!(&change, Edit::Reset);
        let epoch = match lane.enqueue(change) {
            Ok(epoch) => epoch,
            Err(error) => {
                app.notice = Some(error);
                cx.notify();
                return;
            }
        };
        app.notice = None;
        // A fast Back must reload Home and wait on the accepted write, even if
        // the UI has not yet received the worker acknowledgement.
        app.home.complete = false;
        if reset {
            self.cancel_home_display_name(cx);
        }
        if let Some(epoch) = epoch {
            let (done, completion) = tokio::sync::oneshot::channel();
            let app = self.app();
            app.finishing.retain(|job| job.clone().now_or_never().is_none());
            app.finishing.push(
                async move {
                    let _ = completion.await;
                }
                .boxed()
                .shared(),
            );
            let (tx, mut rx) = tokio::sync::watch::channel(None);
            let work = writer::Work::new(lane.clone(), epoch, tx, done);
            crate::desktop::rt().spawn_blocking(move || work.run(data));
            cx.spawn(async move |weak, cx| {
                while rx.changed().await.is_ok() {
                    let event = rx.borrow_and_update().clone();
                    if let Some(event) = event {
                        let _ = weak.update(cx, |v, cx| v.apply_catalog_write(&lane, event, cx));
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn apply_catalog_write(&mut self, lane: &WriteLane, event: Event, cx: &mut gpui::Context<Self>) {
        let Some(app) = self.desktop.as_mut() else {
            return;
        };
        if !app
            .native_settings
            .catalog_writer
            .as_ref()
            .is_some_and(|current| current.same(lane))
            || !app.data.as_ref().is_some_and(|d| event.state.snapshot.bound(d))
            || event.state.sequence <= app.native_settings.catalog_writer_seen
        {
            return;
        }
        app.native_settings.catalog_writer_seen = event.state.sequence;
        app.native_settings.catalogs = Some(event.state.snapshot);
        if let Some(error) = event.error {
            app.notice = Some(error);
        } else {
            app.home.complete = false;
        }
        // No focus reset, field replacement or caret movement: the user's draft
        // may already be ahead of this acknowledgement.
        cx.notify();
    }

    fn toggle_catalog_name(
        &mut self,
        expected: Snapshot,
        key: String,
        initial: String,
        cx: &mut gpui::Context<Self>,
    ) {
        let a = self.app();
        if !current(a, &expected) {
            return;
        }
        if a.native_settings.home_display_editor.as_ref() == Some(&key) {
            self.cancel_home_display_name(cx);
            return;
        }
        a.native_settings.home_display_editor = Some(key);
        a.fields.home_display_name = initial;
        a.fields.focus_on(Field::HomeDisplayName);
        cx.notify();
    }

    // Invoke after committed text changes, not intermediate marked IME composition.
    pub(in crate::desktop) fn catalog_name_edited(&mut self, cx: &mut gpui::Context<Self>) {
        let a = self.app();
        let Some(expected) = a.native_settings.catalogs.clone() else {
            return;
        };
        if !current(a, &expected) {
            return;
        }
        let Some(key) = a.native_settings.home_display_editor.clone() else {
            return;
        };
        let draft = &a.fields.home_display_name;
        if draft.trim().chars().count() > 80 || draft.chars().any(char::is_control) {
            a.notice = Some("Use a catalog display name of up to 80 characters without line breaks.".into());
            cx.notify();
            return;
        }
        let title = draft.trim().to_owned();
        self.edit_catalog_settings(expected, Edit::Title(key, title), cx);
    }

    // Existing Enter path remains a harmless commit hook, not a required Save action.
    pub(in crate::desktop) fn save_catalog_name(&mut self, cx: &mut gpui::Context<Self>) {
        self.catalog_name_edited(cx);
    }
}
