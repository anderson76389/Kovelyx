#![cfg(all(feature = "offscreen-fixtures", target_os = "linux"))]
//! Independent synthetic form: actual GPUI focus/input and exact new helper, no accounts or network.
use gpui::{AppContext, Context, HeadlessAppContext, InputEvent, Window, WindowHandle, px, size};
use std::sync::Arc;
#[path = "../src/desktop"]
mod desktop {
    use gpui::{
        Bounds, Context, Div, EntityInputHandler, FocusHandle, KeyDownEvent, MouseButton, Pixels,
        Point, Render, Stateful, UTF16Selection, Window, canvas, div, prelude::*, px, rgb,
    };
    use std::{
        cell::{Cell, RefCell},
        ops::Range,
    };
    mod auth_interaction;
    use auth_interaction::{EMAIL_CONFIRM_NOTICE, EditEpoch};
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum Field {
        Email,
        Password,
        Other,
    }
    pub enum Page {
        Auth,
        Other,
    }
    #[derive(Default)]
    struct Fields {
        focus: Option<Field>,
        pending_focus: Cell<bool>,
        marked: Option<Range<usize>>,
        layout: RefCell<Option<()>>,
        selection: Range<usize>,
        reversed: bool,
        auth_edit_epoch: EditEpoch,
        email: String,
        password: String,
    }
    #[derive(Default)]
    struct Ui {
        blur_pending: bool,
    }
    pub struct Desktop {
        page: Page,
        loading: bool,
        notice: Option<String>,
        fields: Fields,
        auth_ui: Ui,
    }
    pub struct Player {
        desk: Desktop,
        focus: FocusHandle,
        email_focus: FocusHandle,
        password_focus: FocusHandle,
        other_focus: FocusHandle,
        submits: usize,
    }
    impl Player {
        pub fn new(cx: &mut Context<Self>) -> Self {
            Self {
                desk: Desktop {
                    page: Page::Auth,
                    loading: false,
                    notice: None,
                    fields: Fields::default(),
                    auth_ui: Ui::default(),
                },
                focus: cx.focus_handle(),
                email_focus: cx.focus_handle().tab_index(0).tab_stop(true),
                password_focus: cx.focus_handle().tab_index(0).tab_stop(true),
                other_focus: cx.focus_handle().tab_index(0).tab_stop(true),
                submits: 0,
            }
        }
        fn app(&mut self) -> &mut Desktop {
            &mut self.desk
        }
        fn field_text(&self, f: Field) -> &str {
            match f {
                Field::Email => &self.desk.fields.email,
                Field::Password => &self.desk.fields.password,
                Field::Other => "",
            }
        }
        fn replace(&mut self, f: Field, insertion: &str, delete_last: bool) {
            // Deliberately small synthetic single-line adapter. The actual newly
            // authored epoch and notice functions are used; no private editor copied.
            if insertion.chars().any(|c| c.is_control()) {
                return;
            }
            let before = self.desk.fields.auth_edit_epoch.snapshot();
            let value = match f {
                Field::Email => &mut self.desk.fields.email,
                Field::Password => &mut self.desk.fields.password,
                Field::Other => return,
            };
            let changed = if delete_last {
                value.pop().is_some()
            } else {
                value.push_str(insertion);
                !insertion.is_empty()
            };
            self.desk
                .fields
                .auth_edit_epoch
                .note_replacement(f, changed);
            self.desk.clear_auth_error_after_edit(before);
        }
        fn focus_field(&mut self, f: Field, w: &mut Window, cx: &mut Context<Self>) {
            self.desk.fields.focus = Some(f);
            match f {
                Field::Email => self.email_focus.focus(w, cx),
                Field::Password => self.password_focus.focus(w, cx),
                Field::Other => self.other_focus.focus(w, cx),
            };
            cx.notify();
        }
        fn submit(&mut self, cx: &mut Context<Self>) {
            self.submits += 1;
            self.desk.request_auth_blur();
            cx.notify();
        }
        fn field(&self, f: Field, cx: &Context<Self>) -> Stateful<Div> {
            let handle = match f {
                Field::Email => self.email_focus.clone(),
                Field::Password => self.password_focus.clone(),
                Field::Other => self.other_focus.clone(),
            };
            let label = match f {
                Field::Email => "Email",
                Field::Password => "Password",
                Field::Other => "Other",
            };
            let active = self.desk.fields.focus == Some(f);
            let entity = cx.entity();
            let h = handle.clone();
            div()
                .id(label)
                .w_full()
                .h(px(48.))
                .bg(rgb(0x333333))
                .track_focus(&handle)
                .tab_index(0)
                .child(label)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, w, cx| {
                            if active {
                                w.handle_input(
                                    &h,
                                    gpui::ElementInputHandler::new(bounds, entity.clone()),
                                    cx,
                                );
                            }
                        },
                    )
                    .h(px(20.))
                    .w_full(),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, w, cx| v.focus_field(f, w, cx)),
                )
        }
        pub fn set_notice(&mut self, message: &str, cx: &mut Context<Self>) {
            self.desk.notice = Some(message.to_owned());
            cx.notify()
        }
        pub fn set_busy(&mut self, value: bool, cx: &mut Context<Self>) {
            self.desk.loading = value;
            cx.notify()
        }
        pub fn notice(&self) -> Option<&str> {
            self.desk.notice.as_deref()
        }
        pub fn confirmation() -> &'static str {
            EMAIL_CONFIRM_NOTICE
        }
        pub fn actual_focus(&self, w: &Window) -> Option<Field> {
            if self.email_focus.is_focused(w) {
                Some(Field::Email)
            } else if self.password_focus.is_focused(w) {
                Some(Field::Password)
            } else if self.other_focus.is_focused(w) {
                Some(Field::Other)
            } else {
                None
            }
        }
        pub fn logical_focus(&self) -> Option<Field> {
            self.desk.fields.focus
        }
        pub fn root_focused(&self, w: &Window) -> bool {
            self.focus.is_focused(w)
        }
        pub fn prime_composition(&mut self) {
            self.desk.fields.marked = Some(0..1);
            self.desk.fields.pending_focus.set(true);
            *self.desk.fields.layout.borrow_mut() = Some(());
            self.desk.fields.selection = 0..1;
            self.desk.fields.reversed = true;
        }
        pub fn clean_composition(&self) -> bool {
            self.desk.fields.marked.is_none()
                && !self.desk.fields.pending_focus.get()
                && self.desk.fields.layout.borrow().is_none()
                && self.desk.fields.selection.is_empty()
                && !self.desk.fields.reversed
        }
        pub fn count(&self) -> usize {
            self.submits
        }
        pub fn length(&self, field: Field) -> usize {
            self.field_text(field).len()
        }
        pub fn queue_old_password_focus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
            let entity = cx.entity();
            let handle = self.password_focus.clone();
            w.defer(cx, move |w, cx| {
                if entity
                    .read(cx)
                    .desk
                    .focus_request_is_current(Field::Password)
                {
                    handle.focus(w, cx);
                }
            });
        }
        pub fn blur_now(&mut self, cx: &mut Context<Self>) {
            self.submit(cx);
        }
        pub fn leave_before_render(&mut self, w: &mut Window, cx: &mut Context<Self>) {
            self.desk.request_auth_blur();
            self.desk.page = Page::Other;
            self.focus_field(Field::Other, w, cx);
        }
    }
    impl Render for Player {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.apply_auth_blur(w, cx);
            let root = div()
                .id("synthetic-auth-root")
                .track_focus(&self.focus)
                .tab_group()
                .tab_stop(false)
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(0x111111))
                .on_key_down(cx.listener(|v, e: &KeyDownEvent, w, cx| {
                    let f = v.desk.fields.focus;
                    match e.keystroke.key.as_str() {
                        "tab" => {
                            let next = match f {
                                Some(Field::Email) => Field::Password,
                                _ => Field::Email,
                            };
                            v.focus_field(next, w, cx);
                            cx.stop_propagation();
                        }
                        "backspace" => {
                            if let Some(f) = f {
                                v.replace(f, "", true);
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }
                        "enter" if f == Some(Field::Password) => {
                            v.submit(cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }));
            if !matches!(self.desk.page, Page::Auth) {
                return root.child(self.field(Field::Other, cx));
            }
            root.child(self.field(Field::Email, cx))
                .child(self.field(Field::Password, cx))
                .child(
                    div()
                        .id("synthetic-submit")
                        .h(px(48.))
                        .w_full()
                        .tab_index(0)
                        .child("Submit")
                        .on_click(cx.listener(|v, _, _, cx| v.submit(cx))),
                )
        }
    }
    impl EntityInputHandler for Player {
        fn text_for_range(
            &mut self,
            r: Range<usize>,
            adj: &mut Option<Range<usize>>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<String> {
            let field = self.desk.fields.focus?;
            let len = self.field_text(field).len();
            let r = r.start.min(len)..r.end.min(len);
            *adj = Some(r.clone());
            Some(if field == Field::Password {
                "•".repeat(r.len())
            } else {
                self.field_text(field)[r].to_owned()
            })
        }
        fn selected_text_range(
            &mut self,
            _: bool,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<UTF16Selection> {
            self.desk.fields.focus?;
            Some(UTF16Selection {
                range: self.desk.fields.selection.clone(),
                reversed: false,
            })
        }
        fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
            self.desk.fields.marked.clone()
        }
        fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
            self.desk.fields.marked = None;
        }
        fn replace_text_in_range(
            &mut self,
            _: Option<Range<usize>>,
            s: &str,
            _: &mut Window,
            cx: &mut Context<Self>,
        ) {
            if let Some(f) = self.desk.fields.focus {
                self.replace(f, s, false);
                cx.notify();
            }
        }
        fn replace_and_mark_text_in_range(
            &mut self,
            _: Option<Range<usize>>,
            s: &str,
            _: Option<Range<usize>>,
            _: &mut Window,
            cx: &mut Context<Self>,
        ) {
            if let Some(f) = self.desk.fields.focus {
                self.replace(f, s, false);
                self.desk.fields.marked = Some(0..1);
                cx.notify();
            }
        }
        fn bounds_for_range(
            &mut self,
            _: Range<usize>,
            b: Bounds<Pixels>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<Bounds<Pixels>> {
            Some(b)
        }
        fn character_index_for_point(
            &mut self,
            _: Point<Pixels>,
            _: &mut Window,
            _: &mut Context<Self>,
        ) -> Option<usize> {
            None
        }
        fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
            self.desk.fields.focus.is_some()
        }
    }
}
use desktop::{Field, Player};
fn setup() -> (HeadlessAppContext, WindowHandle<Player>) {
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let w = app
        .open_window(size(px(400.), px(300.)), |_, cx| cx.new(Player::new))
        .unwrap();
    app.simulate_window_scale_factor_change(w.into(), 1.);
    check(&mut app, w, |_, _, _| {});
    (app, w)
}
fn check(
    app: &mut HeadlessAppContext,
    w: WindowHandle<Player>,
    f: impl FnOnce(&mut Player, &mut Window, &mut Context<Player>),
) {
    app.update_window(w.into(), |root, win, cx| {
        root.downcast::<Player>()
            .unwrap()
            .update(cx, |v, cx| f(v, win, cx));
        win.draw(cx).clear(cx);
    })
    .unwrap();
    app.run_until_parked();
}
fn key(app: &mut HeadlessAppContext, w: WindowHandle<Player>, key: &'static str) {
    app.update_window(w.into(), |_, win, cx| {
        win.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
        win.draw(cx).clear(cx);
    })
    .unwrap();
    app.run_until_parked();
}
fn click(app: &mut HeadlessAppContext, w: WindowHandle<Player>, y: f32) {
    let p = gpui::point(px(30.), px(y));
    app.update_window(w.into(), |_, win, cx| {
        win.dispatch_event(
            gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: p,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
        win.dispatch_event(
            gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: p,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        win.draw(cx).clear(cx);
    })
    .unwrap();
    app.run_until_parked();
}
#[test]
fn actual_ime_and_keyboard_effective_edits_clear_only_auth_errors() {
    let (mut a, w) = setup();
    click(&mut a, w, 20.);
    check(&mut a, w, |v, win, cx| {
        assert_eq!(v.actual_focus(win), Some(Field::Email));
        v.set_notice("synthetic stale error", cx)
    });
    key(&mut a, w, "a");
    check(&mut a, w, |v, _, cx| {
        assert_eq!(v.length(Field::Email), 1);
        assert!(v.notice().is_none());
        v.set_notice("synthetic stale error", cx)
    });
    key(&mut a, w, "right");
    check(&mut a, w, |v, _, _| {
        assert_eq!(v.notice(), Some("synthetic stale error"))
    });
    key(&mut a, w, "tab");
    check(&mut a, w, |v, win, _| {
        assert_eq!(v.actual_focus(win), Some(Field::Password))
    });
    key(&mut a, w, "b");
    check(&mut a, w, |v, _, cx| {
        assert_eq!(v.length(Field::Password), 1);
        assert!(v.notice().is_none());
        v.set_busy(true, cx);
        v.set_notice("synthetic in-flight status", cx)
    });
    key(&mut a, w, "c");
    check(&mut a, w, |v, _, cx| {
        assert_eq!(v.notice(), Some("synthetic in-flight status"));
        v.set_busy(false, cx);
        v.set_notice(Player::confirmation(), cx)
    });
    key(&mut a, w, "d");
    check(&mut a, w, |v, _, cx| {
        assert_eq!(v.notice(), Some(Player::confirmation()));
        v.set_notice("synthetic stale error", cx)
    });
    key(&mut a, w, "backspace");
    check(&mut a, w, |v, _, _| {
        assert_eq!(v.length(Field::Password), 2);
        assert!(v.notice().is_none());
    });
}
#[test]
fn actual_submit_keyboard_and_mouse_remove_physical_field_focus() {
    let (mut a, w) = setup();
    click(&mut a, w, 65.);
    check(&mut a, w, |v, win, _| {
        assert_eq!(v.actual_focus(win), Some(Field::Password));
        v.prime_composition();
    });
    key(&mut a, w, "enter");
    check(&mut a, w, |v, win, _| {
        assert_eq!(v.count(), 1);
        assert!(v.root_focused(win));
        assert_eq!(v.actual_focus(win), None);
        assert_eq!(v.logical_focus(), None);
        assert!(v.clean_composition());
    });
    key(&mut a, w, "z");
    check(&mut a, w, |v, _, _| {
        assert_eq!(v.length(Field::Password), 0)
    });
    click(&mut a, w, 20.);
    check(&mut a, w, |v, _, _| v.prime_composition());
    click(&mut a, w, 115.);
    check(&mut a, w, |v, win, _| {
        assert_eq!(v.count(), 2);
        assert!(v.root_focused(win));
        assert!(v.clean_composition());
    });
}
#[test]
fn blur_pending_does_not_steal_focus_on_fast_navigation() {
    let (mut a, w) = setup();
    click(&mut a, w, 20.);
    check(&mut a, w, |v, win, cx| v.leave_before_render(win, cx));
    check(&mut a, w, |v, win, _| {
        assert_eq!(v.actual_focus(win), Some(Field::Other));
        assert_eq!(v.logical_focus(), Some(Field::Other));
    });
}

#[test]
fn actual_queued_canvas_focus_cannot_restore_auth_field_after_blur() {
    let (mut a, w) = setup();
    click(&mut a, w, 65.);
    check(&mut a, w, |v, win, cx| {
        v.queue_old_password_focus(win, cx);
        v.blur_now(cx);
    });
    check(&mut a, w, |v, win, _| {
        assert!(v.root_focused(win));
        assert_eq!(v.actual_focus(win), None);
        assert_eq!(v.logical_focus(), None);
    });
}
#[test]
fn no_op_backspace_and_non_auth_page_do_not_clear_notice() {
    let (mut a, w) = setup();
    click(&mut a, w, 20.);
    check(&mut a, w, |v, _, cx| {
        v.set_notice("synthetic stale error", cx)
    });
    key(&mut a, w, "backspace");
    check(&mut a, w, |v, _, _| {
        assert_eq!(v.notice(), Some("synthetic stale error"))
    });
    check(&mut a, w, |v, win, cx| v.leave_before_render(win, cx));
    key(&mut a, w, "a");
    check(&mut a, w, |v, _, _| {
        assert_eq!(v.notice(), Some("synthetic stale error"))
    });
}
