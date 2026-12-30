use super::auth_semantics::{self, AuthFieldKind};
use gpui::{
    AppContext, Context, HeadlessAppContext, Render, TestAppContext, Window, div, prelude::*, px, rgb, size,
};
use std::sync::Arc;

struct Specimen {
    annotated: bool,
}
impl Render for Specimen {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Fixed placeholder-only synthetic controls; no user input or account state.
        let heading = div()
            .text_size(px(24.))
            .text_color(rgb(0xf5f7f8))
            .child("Sign in");
        let field = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .aria_label(label)
                .tab_index(0)
                .w(px(280.))
                .h(px(48.))
                .bg(rgb(0x282828))
                .child(div().text_color(rgb(0xaaaaaa)).text_size(px(16.)).child(label))
        };
        let email = field("fixture-email", "Email");
        let password = field("fixture-password", "Password");
        let root = div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(18.))
            .bg(rgb(0x111111));
        if self.annotated {
            root.child(auth_semantics::heading(heading, "Sign in"))
                .child(auth_semantics::input(email, AuthFieldKind::Email))
                .child(auth_semantics::input(password, AuthFieldKind::Password))
        } else {
            root.child(heading).child(email).child(password)
        }
    }
}

#[gpui::test]
fn actual_semantic_nodes(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| Specimen { annotated: true });
    cx.simulate_accessibility_activation();
    cx.update(|w, app| {
        w.draw(app).clear(app);
    });
    let tree = cx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("captured GPUI AccessKit update");
    let v: serde_json::Value = serde_json::from_str(&tree).unwrap();
    let nodes = v["nodes"].as_object().unwrap();
    for (role, label) in [
        ("Heading", "Sign in"),
        ("EmailInput", "Email"),
        ("PasswordInput", "Password"),
    ] {
        let found = nodes
            .values()
            .filter(|n| n["aria"]["role"] == role && n["aria"]["label"] == label)
            .collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "expected one synthetic semantic node: {role}");
        assert!(
            found[0]["aria"].get("value").is_none(),
            "unexpected accessibility content"
        );
        assert!(
            found[0]["aria"]["on_action"]
                .as_array()
                .is_none_or(|a| !a.iter().any(|action| action == "SetValue"))
        );
        println!("synthetic role={role} label={label} value=absent");
    }
}

#[test]
fn same_visible_pixels_after_annotation() {
    let mut app = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let mut frames = Vec::new();
    for annotated in [false, true] {
        let handle = app
            .open_window(size(px(640.), px(480.)), move |_, cx| {
                cx.new(|_| Specimen { annotated })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(handle.into(), 1.);
        app.update_window(handle.into(), |_, w, cx| w.draw(cx).clear(cx))
            .unwrap();
        let frame = app.capture_screenshot(handle.into()).unwrap();
        assert_eq!(frame.dimensions(), (640, 480));
        // Reject blank passes by observing both text and field backgrounds.
        assert!(frame.pixels().any(|p| p.0[..3] == [40, 40, 40]));
        assert!(frame.pixels().any(|p| p.0[..3].iter().all(|v| *v > 150)));
        frames.push(frame);
    }
    let count = frames[0]
        .pixels()
        .zip(frames[1].pixels())
        .filter(|(a, b)| a != b)
        .count();
    println!("annotated vs baseline differing pixels={count} / 307200");
    assert_eq!(count, 0);
}
