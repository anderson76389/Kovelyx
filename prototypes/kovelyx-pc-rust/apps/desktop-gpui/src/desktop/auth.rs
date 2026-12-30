//! The native AuthScreen. Only display state lives here; authentication uses the existing
//! scoped Accounts service, OS credential vault, and profile gate.
use super::*;
use gpui::{App, Canvas, Div, FontWeight, RenderImage, Role, div, px, rgb, rgba, svg};
use std::cell::RefCell;

const TEXT: u32 = 0xf5f7f8;
const SECONDARY: u32 = 0x969ca3;
const MUTED: u32 = 0x6e7178;
#[derive(Default)]
pub(super) struct Ui {
    pub(super) revealed: bool,
    pub(super) blur_pending: bool,
    serial: u64,
    link: Link,
    worker: Option<tokio::task::AbortHandle>,
    pub(super) server: Option<auth_server::Choice>,
}
#[derive(Default)]
enum Link {
    #[default]
    Idle,
    Starting,
    Waiting {
        code: String,
        url: String,
    },
    Completing,
    Failed {
        expired: bool,
    },
}
impl Ui {
    pub(super) fn is_completing(&self) -> bool {
        matches!(self.link, Link::Completing)
    }
    pub(super) fn cancel_link(&mut self) {
        use std::sync::atomic::{AtomicU64, Ordering};
        // A fresh Desktop after logout must not reuse a pending auth task's identifier.
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.serial = NEXT.fetch_add(1, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            worker.abort()
        }
        self.link = Link::Idle;
    }
}
impl Drop for Ui {
    fn drop(&mut self) {
        self.cancel_link()
    }
}

impl Player {
    fn start_auth_link(&mut self, cx: &mut Context<Self>) {
        let Some(accounts) = self.cloud() else { return };
        let Ok(device) = accounts.configured_device_link() else {
            return;
        };
        let d = self.app();
        if d.loading || d.signup || !matches!(d.page, Page::Auth) {
            return;
        }
        d.auth_ui.cancel_link();
        d.auth_ui.revealed = false;
        d.auth_ui.link = Link::Starting;
        d.request_auth_blur();
        d.notice = None;
        let serial = d.auth_ui.serial;
        let (sender, mut statuses) = tokio::sync::mpsc::unbounded_channel();
        let worker = rt().spawn(async move {
            device
                .run(move |status| sender.send(status).map_err(|_| nuvio_sync::AuthError::Transport))
                .await
        });
        d.auth_ui.worker = Some(worker.abort_handle());
        cx.spawn(async move |this, cx| {
            while let Some(status) = statuses.recv().await {
                let _ = this.update(cx, |v, cx| {
                    let Some(d) = v.desktop.as_mut() else { return };
                    if !matches!(d.page, Page::Auth) || d.auth_ui.serial != serial {
                        return;
                    }
                    d.auth_ui.link = match status {
                        nuvio_sync::LinkStatus::Waiting { code, url } => Link::Waiting { code, url },
                        nuvio_sync::LinkStatus::Completing => Link::Completing,
                    };
                    cx.notify()
                });
            }
            let grant = worker.await.unwrap_or(Err(nuvio_sync::AuthError::Transport));
            let _ = this.update(cx, |v, cx| {
                let Some(d) = v.desktop.as_mut() else { return };
                if !matches!(d.page, Page::Auth) || d.auth_ui.serial != serial {
                    return;
                }
                d.auth_ui.worker = None;
                let grant = match grant {
                    Ok(grant) => grant,
                    Err(error) => {
                        d.auth_ui.link = Link::Failed {
                            expired: matches!(error, nuvio_sync::AuthError::Expired),
                        };
                        cx.notify();
                        return;
                    }
                };
                d.auth_ui.link = Link::Completing;
                v.job(
                    async move {
                        accounts
                            .accept_link(grant)
                            .await
                            .map_err(|_| "Could not complete link sign-in.")?;
                        accounts
                            .pull_profiles()
                            .await
                            .map_err(|_| "Could not load profiles.".into())
                    },
                    cx,
                    |v, state, cx| v.profile_gate(state, cx),
                );
            });
        })
        .detach();
        cx.notify();
    }
}

/// `submit_failure`: what the account service says, or a general text.
pub(super) fn refused(error: Option<nuvio_sync::AuthError>, signup: bool) -> String {
    match error {
        Some(nuvio_sync::AuthError::RejectedDetail(_, why)) if !why.trim().is_empty() => why,
        _ if signup => nuvio_core::ui_text::marker("auth_sign_up_failed"),
        _ => nuvio_core::ui_text::marker("auth_sign_in_failed"),
    }
}

fn link_control(a: &Desktop, scale: f32, height: f32, cx: &Context<Player>) -> Div {
    let cancel = |v: &mut Player, cx: &mut Context<Player>| {
        v.app().auth_ui.cancel_link();
        cx.notify();
    };
    match &a.auth_ui.link {
        Link::Idle => box_column().child(control(
            "device-link",
            crate::locale::tr(cx, "compose_auth_link_sign_in", "Sign In with Link"),
            (height, scale),
            false,
            !a.loading,
            cx,
            |v, cx| v.start_auth_link(cx),
        )),
        Link::Starting => box_column()
            .child(control(
                "device-link-status",
                crate::locale::tr(cx, "compose_auth_link_creating_code", "Creating code…"),
                (height, scale),
                false,
                false,
                cx,
                |_, _| {},
            ))
            .child(gap(8.))
            .child(control(
                "device-link-cancel",
                crate::locale::tr(cx, "action_cancel", "Cancel"),
                (height, scale),
                false,
                true,
                cx,
                cancel,
            )),
        Link::Completing if a.loading || a.auth_ui.worker.is_some() => box_column().child(control(
            "device-link-status",
            crate::locale::tr(cx, "compose_auth_link_signing_in", "Signing in…"),
            (height, scale),
            false,
            false,
            cx,
            |_, _| {},
        )),
        Link::Completing | Link::Failed { .. } => box_column()
            .child(line(
                if matches!(a.auth_ui.link, Link::Failed { expired: true }) {
                    crate::locale::tr(cx, "compose_auth_link_code_expired", "This code expired.")
                } else {
                    crate::locale::tr(cx, "compose_auth_link_failed", "Link sign-in failed.")
                },
                13. * scale,
                18. * scale,
                FontWeight::NORMAL,
                0xe36a8a,
            ))
            .child(gap(8.))
            .child(control(
                "device-link-retry",
                crate::locale::tr(cx, "compose_auth_link_try_again", "Try Again"),
                (height, scale),
                false,
                !a.loading,
                cx,
                |v, cx| v.start_auth_link(cx),
            )),
        Link::Waiting { code, url } => {
            // The shared DeviceLink service has checked this verification URL against
            // the selected route's allowed origin. Never open it until the person clicks.
            let url = url.clone();
            box_column()
                .child(
                    box_row()
                        .h(px(69. * scale))
                        .w_full()
                        .justify_center()
                        .rounded(px(18. * scale))
                        .border_1()
                        .border_color(rgba(0xffffff17))
                        .bg(rgba(0xffffff08))
                        .child(
                            line(code.clone(), 25. * scale, 32. * scale, FontWeight::BOLD, TEXT)
                                .text_center(),
                        ),
                )
                .child(gap(12. * scale))
                .child(control(
                    "device-link-visit",
                    if url::Url::parse(&url).is_ok_and(|u| {
                        u.scheme() == "https" && u.host_str() == Some("nuvio.tv") && u.port().is_none()
                    }) {
                        crate::locale::tr(cx, "compose_auth_link_open", "Open nuvio.tv/link")
                    } else {
                        crate::locale::tr(cx, "settings_debrid_device_auth_open", "Open link")
                    },
                    (height, scale),
                    true,
                    true,
                    cx,
                    move |_, cx| cx.open_url(&url),
                ))
                .child(gap(8. * scale))
                .child(
                    line(
                        crate::locale::tr(cx, "compose_auth_link_waiting", "Waiting for approval…"),
                        13. * scale,
                        18. * scale,
                        FontWeight::NORMAL,
                        SECONDARY,
                    )
                    .text_center(),
                )
                .child(
                    box_row().justify_center().child(
                        div()
                            .id("device-link-cancel")
                            .role(Role::Button)
                            .reach(cx)
                            .aria_label(crate::locale::tr(cx, "compose_auth_link_cancel", "Cancel"))
                            .cursor_pointer()
                            .px(px(12. * scale))
                            .h(px(30. * scale))
                            .flex()
                            .items_center()
                            .justify_center()
                            .focus_visible(|c| c.rounded(px(5.)).border_1().border_color(rgb(0xbab3cd)))
                            .child(line(
                                crate::locale::tr(cx, "compose_auth_link_cancel", "Cancel"),
                                12. * scale,
                                17. * scale,
                                FontWeight::MEDIUM,
                                TEXT,
                            ))
                            .on_click(cx.listener(move |v, _, _, cx| cancel(v, cx))),
                    ),
                )
        }
    }
}
fn box_row() -> Div {
    div().flex().items_center()
}
fn box_column() -> Div {
    div().flex().flex_col()
}
fn gap(height: f32) -> Div {
    div().h(px(height)).flex_none()
}
fn line(text: impl Into<gpui::SharedString>, size: f32, height: f32, weight: FontWeight, tint: u32) -> Div {
    div()
        .lines(size * 1.08, height * 1.08)
        .font_weight(weight)
        .text_color(rgb(tint))
        .child(text.into())
}
fn control(
    id: &'static str,
    label: &'static str,
    dimensions: (f32, f32),
    primary: bool,
    enabled: bool,
    cx: &Context<Player>,
    action: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> gpui::Stateful<Div> {
    let (height, scale) = dimensions;
    box_row()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_stop(enabled)
        .when(enabled, |s| s.cursor_pointer())
        .w_full()
        .h(px(height))
        .justify_center()
        .rounded(px(16.))
        .bg(if primary {
            rgba(0xf5f5f5ff)
        } else {
            rgba(0xffffff0d)
        })
        .when(!primary, |s| s.border_1().border_color(rgba(0xffffff17)))
        .when(enabled, |s| {
            s.hover(|b| {
                b.bg(if primary {
                    rgba(0xffffffff)
                } else {
                    rgba(0xffffff1b)
                })
            })
        })
        .focus_visible(|s| s.border_1().border_color(rgb(0xbab3cd)))
        .when(!enabled, |s| s.opacity(0.55))
        .child(line(
            label,
            14.8 * scale,
            22. * scale,
            FontWeight::MEDIUM,
            if primary { 0x111111 } else { TEXT },
        ))
        .on_click(cx.listener(move |v, _, _, cx| {
            if enabled {
                action(v, cx)
            }
        }))
}
fn auth_field(
    field: Field,
    id: &'static str,
    name: &'static str,
    scale: f32,
    large: bool,
    d: &Desktop,
    cx: &Context<Player>,
) -> Div {
    let password = field == Field::Password;
    let icon = if password { "auth-lock" } else { "auth-email" };
    let active = d.fields.focus == Some(field);
    let mut field = box_row()
        .w_full()
        .h(px(if large { 58. * scale } else { 56. }))
        .px(px(if large { 18. * scale } else { 16. }))
        .gap(px(12.))
        .rounded(px(14.))
        .bg(rgba(if large { 0xffffff0a } else { 0xffffff09 }))
        .border_1()
        .border_color(rgba(if active { 0xffffff4a } else { 0xffffff14 }))
        .child(
            svg()
                .path(icon)
                .size(px(if large { 20. * scale } else { 19. }))
                .flex_none()
                .text_color(rgb(MUTED)),
        )
        .child(
            super::text_field::auth_input(field, id, name, d, scale, cx)
                .flex_1()
                .min_w_0(),
        );
    if password {
        let revealed = d.auth_ui.revealed;
        let label = if revealed {
            crate::locale::tr(cx, "settings_hide_secret", "Hide")
        } else {
            crate::locale::tr(cx, "settings_show_secret", "Show")
        };
        field = field.child(
            box_row()
                .id("auth-visibility")
                .aria_label(label)
                .role(Role::Button)
                .reach(cx)
                .size(px(30.))
                .flex_none()
                .cursor_pointer()
                .justify_center()
                .rounded_full()
                .focus_visible(|s| s.bg(rgba(0xffffff20)))
                .child(
                    svg()
                        .path(if revealed {
                            "auth-visibility-off"
                        } else {
                            "auth-visibility"
                        })
                        .size(px(if large { 21. * scale } else { 20. }))
                        .text_color(rgb(SECONDARY)),
                )
                .on_click(cx.listener(|v, _, _, cx| {
                    let d = v.app();
                    d.auth_ui.revealed = !d.auth_ui.revealed;
                    cx.notify()
                })),
        );
    }
    field
}
// The original mobile layout has 30 logical pixels of horizontal padding
// before applying its 342-pixel centered content cap. In particular a 360 px
// window has a 300 px form, not a 342 px form.
fn mobile_content_width(width: f32) -> f32 {
    (width - 60.).clamp(0., 342.)
}

#[cfg(test)]
mod responsive_layout_tests {
    use super::mobile_content_width;

    #[test]
    fn mobile_content_retains_reference_margins_and_width_cap() {
        for (window, expected) in [
            (899., 342.),
            (700., 342.),
            (402., 342.),
            (390., 330.),
            (360., 300.),
            (320., 260.),
        ] {
            assert_eq!(mobile_content_width(window), expected);
        }
    }
}

/// Where the account service is, when it is not the official one.
fn own_server(a: &Desktop) -> Option<String> {
    match &a.host {
        Some(Host::Cloud(_, servers)) => servers.custom(),
        _ => None,
    }
}

pub(super) fn render(a: &Desktop, width: f32, height: f32, cx: &Context<Player>) -> Div {
    let large = width >= 900.;
    let scale = if large {
        (width / 1194.).clamp(1., 1.32)
    } else {
        1.
    };
    let pane = (width * 0.3).clamp(460. * scale, 720. * scale);
    let form_pad = (pane * 0.14).clamp(48., 96.);
    let busy = a.loading;
    let signup = a.signup;
    let title = if signup {
        crate::locale::tr(cx, "compose_auth_create_account", "Create Account")
    } else {
        crate::locale::tr(cx, "compose_auth_welcome_back", "Welcome Back")
    };
    let tagline = crate::locale::tr(
        cx,
        "compose_auth_sign_up_subtitle",
        "Sign up to sync your data across devices",
    );
    let subtitle = if signup {
        tagline
    } else {
        crate::locale::tr(
            cx,
            "compose_auth_sign_in_subtitle",
            "Sign in to access your library and progress",
        )
    };
    let heading = line(
        title,
        if large { 28.6 * scale } else { 28. },
        if large { 33. * scale } else { 31. },
        FontWeight::SEMIBOLD,
        TEXT,
    );
    let mut form = box_column()
        .w_full()
        .child(super::auth_semantics::heading(heading, title))
        .children(own_server(a).map(|address| {
            line(
                address,
                14. * dialog::SCALE,
                20. * dialog::SCALE,
                FontWeight::NORMAL,
                TEXT,
            )
            .down(8.)
        }))
        .child(gap(if large { 8. } else { 6. }))
        .child(line(
            subtitle,
            15. * scale,
            21. * scale,
            FontWeight::NORMAL,
            SECONDARY,
        ))
        .child(gap(if large { 30. * scale } else { 27. }))
        .child(auth_field(
            Field::Email,
            "email",
            crate::locale::tr(cx, "compose_auth_email", "Email"),
            scale,
            large,
            a,
            cx,
        ))
        .child(gap(14.))
        .child(auth_field(
            Field::Password,
            "password",
            crate::locale::tr(cx, "compose_auth_password", "Password"),
            scale,
            large,
            a,
            cx,
        ));
    if let Some(notice) = &a.notice {
        form = form.child(gap(12.)).child(line(
            crate::locale_format::message(cx, notice),
            13. * scale,
            18. * scale,
            FontWeight::NORMAL,
            0xe36a8a,
        ));
    }
    if signup {
        form = form.child(gap(13. * scale)).child(
            box_row()
                .justify_center()
                .gap_1()
                .child(line(
                    crate::locale::tr(cx, "compose_auth_terms_prefix", "By signing up, I agree to the"),
                    13. * scale,
                    18. * scale,
                    FontWeight::NORMAL,
                    SECONDARY,
                ))
                .child(
                    div()
                        .id("auth-terms")
                        .role(Role::Button)
                        .aria_label(crate::locale::tr(cx, "compose_auth_terms_link", "Terms"))
                        .reach(cx)
                        .cursor_pointer()
                        .child(line(
                            crate::locale::tr(cx, "compose_auth_terms_link", "Terms"),
                            13. * scale,
                            18. * scale,
                            FontWeight::SEMIBOLD,
                            TEXT,
                        ))
                        .on_click(|_, _, cx| cx.open_url("https://nuvio.tv/terms")),
                ),
        );
    }
    form = form
        .child(gap(match (large, signup) {
            (true, true) => 21. * scale,
            (true, false) => 24. * scale,
            (false, true) => 19.,
            (false, false) => 22.,
        }))
        .child(control(
            "submit",
            if busy {
                crate::locale::tr(cx, "compose_auth_link_signing_in", "Signing in…")
            } else if signup {
                crate::locale::tr(cx, "compose_auth_create_account", "Create Account")
            } else {
                crate::locale::tr(cx, "compose_auth_sign_in", "Sign In")
            },
            (if large { 56. * scale } else { 54. }, scale),
            true,
            !busy,
            cx,
            |v, cx| v.login(false, cx),
        ))
        .child(gap(18. * scale))
        .child(
            box_row()
                .justify_center()
                .gap_1()
                .child(line(
                    if signup {
                        crate::locale::tr(
                            cx,
                            "compose_auth_already_have_account",
                            "Already have an account?",
                        )
                    } else {
                        crate::locale::tr(cx, "compose_auth_dont_have_account", "Don't have an account?")
                    },
                    13.5 * scale,
                    18. * scale,
                    FontWeight::NORMAL,
                    SECONDARY,
                ))
                .child(
                    div()
                        .id("swap")
                        .role(Role::Button)
                        .aria_label(if signup {
                            crate::locale::tr(cx, "compose_auth_sign_in", "Sign In")
                        } else {
                            crate::locale::tr(cx, "compose_auth_sign_up", "Sign Up")
                        })
                        .tab_stop(!busy)
                        .cursor_pointer()
                        .child(line(
                            if signup {
                                crate::locale::tr(cx, "compose_auth_sign_in", "Sign In")
                            } else {
                                crate::locale::tr(cx, "compose_auth_sign_up", "Sign Up")
                            },
                            13.5 * scale,
                            18. * scale,
                            FontWeight::SEMIBOLD,
                            TEXT,
                        ))
                        .on_click(cx.listener(|v, _, _, cx| {
                            let d = v.app();
                            if !d.loading {
                                d.signup = !d.signup;
                                d.auth_ui.cancel_link();
                                d.auth_ui.revealed = false;
                                d.notice = None;
                                cx.notify()
                            }
                        })),
                ),
        )
        .child(gap(if large {
            if signup { 26. * scale } else { 27. * scale }
        } else {
            28.
        }))
        .child(
            box_row()
                .gap(px(16.))
                .child(div().flex_1().h(px(1.)).bg(rgba(0xffffff1a)))
                .child(line(
                    crate::locale::tr(cx, "compose_auth_or_separator", "or").trim(),
                    12. * scale,
                    17. * scale,
                    FontWeight::NORMAL,
                    MUTED,
                ))
                .child(div().flex_1().h(px(1.)).bg(rgba(0xffffff1a))),
        )
        .child(gap(if large { 26. * scale } else { 24. }));
    if !signup
        && matches!(&a.host,Some(Host::Cloud(accounts, _)) if accounts.supports_configured_device_link())
    {
        form = form
            .child(link_control(a, scale, if large { 56. * scale } else { 54. }, cx))
            .child(gap(14. * scale));
    }
    form = form
        .child(control(
            "guest",
            crate::locale::tr(
                cx,
                "compose_auth_continue_without_account",
                "Continue Without Account",
            ),
            (if large { 56. * scale } else { 54. }, scale),
            false,
            !busy,
            cx,
            |v, cx| v.login(true, cx),
        ))
        .child(gap(14.))
        .child(
            line(
                crate::locale::tr(
                    cx,
                    "compose_auth_store_locally",
                    "Your data will only be stored locally",
                ),
                13. * scale,
                18. * scale,
                FontWeight::NORMAL,
                MUTED,
            )
            .text_center(),
        );

    let mark = |height| crate::assets::wordmark(cx, a.brand_theme(), height);
    let palette = background(width, height, large);
    let frame = div()
        .relative()
        .size_full()
        .bg(rgb(0x21113b))
        .child(palette.absolute().inset_0());
    if large {
        let brand_pad = (width * 0.055).clamp(56. * scale, 128. * scale);
        frame.child(
            box_row()
                .relative()
                .size_full()
                .child(
                    box_column()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .justify_center()
                        .px(px(brand_pad))
                        .pt(px(4. * scale))
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|v, _, _, cx| {
                                v.app().fields.focus = None;
                                v.app().auth_ui.revealed = false;
                                cx.notify()
                            }),
                        )
                        .child(mark(60. * scale))
                        .child(gap(32. * scale))
                        .child(
                            line(
                                crate::locale::tr(cx, "compose_auth_tagline", "Watch your library, anywhere"),
                                37.4 * scale,
                                45. * scale,
                                FontWeight::SEMIBOLD,
                                TEXT,
                            )
                            .max_w(px(440. * scale)),
                        )
                        .child(gap(16. * scale))
                        .child(
                            line(tagline, 17. * scale, 26. * scale, FontWeight::NORMAL, SECONDARY)
                                .max_w(px(400. * scale)),
                        ),
                )
                .child(
                    div()
                        .id("auth-pane")
                        .w(px(pane))
                        .h_full()
                        .flex_none()
                        .overflow_y_scroll()
                        .bg(rgba(0xffffff06))
                        .border_l_1()
                        .border_color(rgba(0xffffff12))
                        .child(
                            box_column()
                                .w_full()
                                .min_h_full()
                                .justify_center()
                                .pl(px(form_pad - 1.))
                                .pr(px(form_pad))
                                .pt(px(if signup { 8. * scale } else { 1. }))
                                .child(form.when(signup, |form| form.relative().top(px(-2. * scale)))),
                        ),
                ),
        )
    } else {
        frame.child(
            div()
                .id("auth-mobile-scroll")
                .relative()
                .size_full()
                .overflow_y_scroll()
                .child(
                    box_column()
                        .w_full()
                        .min_h_full()
                        .items_center()
                        .pt(px(48.))
                        .pb(px(40.))
                        .child(
                            box_column()
                                .w(px(mobile_content_width(width)))
                                .max_w_full()
                                .items_center()
                                .child(mark(38.))
                                .child(gap(12.))
                                .child(
                                    line(
                                        crate::locale::tr(
                                            cx,
                                            "compose_auth_tagline",
                                            "Watch your library, anywhere",
                                        ),
                                        14.,
                                        20.,
                                        FontWeight::NORMAL,
                                        SECONDARY,
                                    )
                                    .text_center(),
                                )
                                .child(gap(63.))
                                .child(form),
                        ),
                ),
        )
    }
}

type Key = (u16, bool);
type Color = [u8; 3];
thread_local! {
    static RASTERS: RefCell<std::collections::VecDeque<(Key,Option<Arc<RenderImage>>)>> =
        const { RefCell::new(std::collections::VecDeque::new()) };
}
fn sample(t: f32, large: bool) -> Color {
    let values: [[u8; 3]; 8] = [
        [33, 17, 59],
        [33, 17, 59],
        [26, 14, 47],
        [19, 10, 35],
        [10, 6, 15],
        [5, 4, 8],
        [0, 0, 0],
        [0, 0, 0],
    ];
    let stops = if large {
        [0., 0.14, 0.26, 0.36, 0.48, 0.60, 0.70, 1.]
    } else {
        [0., 0.12, 0.24, 0.34, 0.44, 0.58, 0.64, 1.]
    };
    let left = stops.windows(2).position(|s| t <= s[1]).unwrap_or(6);
    let fraction = ((t - stops[left]) / (stops[left + 1] - stops[left])).clamp(0., 1.);
    std::array::from_fn(|i| {
        (f32::from(values[left][i])
            + (f32::from(values[left + 1][i]) - f32::from(values[left][i])) * fraction)
            .round() as u8
    })
}
fn raster(key: Key) -> Arc<RenderImage> {
    let aspect = f32::from(key.0) / 128.;
    let (wi, hi) = if aspect >= 1. {
        (256, (256. / aspect).round() as u32)
    } else {
        ((256. * aspect).round() as u32, 256)
    };
    let angle = (if key.1 { 122_f32 } else { 148_f32 }).to_radians();
    let (dx, dy) = (angle.sin(), -angle.cos());
    let extent = wi as f32 * dx.abs() + hi as f32 * dy.abs();
    let pix = image::RgbaImage::from_fn(wi, hi, |x, y| {
        let t = 0.5
            + ((x as f32 + 0.5 - wi as f32 * 0.5) * dx + (y as f32 + 0.5 - hi as f32 * 0.5) * dy) / extent;
        let [r, g, b] = sample(t, key.1);
        image::Rgba([b, g, r, 255])
    });
    Arc::new(RenderImage::new([image::Frame::new(pix)]))
}
fn backdrop_image(key: Key, cx: &mut App) -> Option<Arc<RenderImage>> {
    let cached = RASTERS.with_borrow_mut(|cache| {
        if let Some(idx) = cache.iter().position(|(k, _)| *k == key) {
            let item = cache.remove(idx).unwrap();
            let value = item.1.clone();
            cache.push_front(item);
            return Some(value);
        }
        if cache.len() >= 4 {
            if let Some(index) = cache.iter().rposition(|(_, image)| image.is_some()) {
                if let Some((_, Some(image))) = cache.remove(index) {
                    cx.drop_image(image, None)
                }
            } else {
                return Some(None);
            }
        }
        cache.push_front((key, None));
        None
    });
    if let Some(value) = cached {
        return value;
    }
    let worker = cx.background_executor().spawn(async move { raster(key) });
    cx.spawn(async move |cx| {
        let img = worker.await;
        cx.update(|cx| {
            RASTERS.with_borrow_mut(|cache| {
                if let Some((_, image)) = cache.iter_mut().find(|(k, _)| *k == key) {
                    *image = Some(img)
                }
            });
            cx.refresh_windows()
        });
    })
    .detach();
    None
}
fn background(width: f32, height: f32, large: bool) -> Canvas<()> {
    let key = (
        ((width / height.max(1.)).clamp(0.125, 8.) * 128.).round() as u16,
        large,
    );
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, w, cx| {
            if let Some(image) = backdrop_image(key, cx) {
                let image_bounds = gpui::Bounds::new(
                    gpui::point(bounds.left() - px(3.), bounds.top() - px(3.)),
                    gpui::size(bounds.size.width + px(6.), bounds.size.height + px(6.)),
                );
                let _ = w.paint_image(bounds, image_bounds, px(0.).into(), image, 0, false);
            }
        },
    )
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
pub(super) fn background_ready() -> bool {
    RASTERS.with_borrow(|cache| cache.iter().any(|(_, image)| image.is_some()))
}

#[cfg(all(test, feature = "offscreen-fixtures", target_os = "linux"))]
mod device_link_fixture {
    use super::*;
    use gpui::{HeadlessAppContext, WindowHandle, size};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        time::Duration,
    };

    const VERIFY: &str = "https://nuvio.tv/link?code=FIXTUR";
    fn service(expires: bool) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let task = std::thread::spawn(move || {
            for i in 0..if expires { 2 } else { 1 } {
                let started = std::time::Instant::now();
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && started.elapsed() < Duration::from_secs(20) =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("missing synthetic device link request: {e}"),
                    }
                };
                socket.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
                let mut reader = BufReader::new(&socket);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let (route, body) = if i == 0 {
                    (
                        "/rest/v1/rpc/start_device_login_session",
                        format!(
                            r#"[{{"device_code":"local-fixture","user_code":"fixtur","verification_uri_complete":"{VERIFY}","poll_interval_seconds":2}}]"#
                        ),
                    )
                } else {
                    (
                        "/rest/v1/rpc/poll_tv_login_session",
                        r#"[{"status":"expired"}]"#.to_owned(),
                    )
                };
                assert_eq!(line.split_whitespace().next(), Some("POST"));
                assert_eq!(line.split_whitespace().nth(1), Some(route));
                let mut length = 0;
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse::<usize>().unwrap()
                    }
                }
                let mut request = vec![0; length];
                reader.read_exact(&mut request).unwrap();
                let request: serde_json::Value = serde_json::from_slice(&request).unwrap();
                if i == 0 {
                    assert_eq!(request["p_redirect_base_url"], "https://nuvio.tv/link")
                }
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        (base, task)
    }

    fn wait(app: &mut HeadlessAppContext, win: WindowHandle<Player>, predicate: impl Fn(&Link) -> bool) {
        let start = std::time::Instant::now();
        loop {
            app.run_until_parked();
            let found = app
                .update_window(win.into(), |root, _, cx| {
                    root.downcast::<Player>()
                        .ok()
                        .unwrap()
                        .update(cx, |v, _| predicate(&v.app().auth_ui.link))
                })
                .unwrap();
            if found {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "synthetic device-link status timed out"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    #[ignore = "run with real offscreen renderer and disposable local device-link service"]
    fn real_desktop_device_link_waiting_cancel_and_expiry() {
        let mut app = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(crate::assets::Assets),
            gpui_platform::current_headless_renderer,
        );
        app.update(|cx| crate::assets::load_fonts(cx));
        let win = app
            .open_window(size(px(1024.), px(860.)), |w, cx| {
                cx.new(|cx| {
                    let mut player = Player::new(w, cx);
                    let mut desktop = Desktop::new();
                    desktop.loading = false;
                    desktop.page = Page::Auth;
                    player.desktop = Some(desktop);
                    player
                })
            })
            .unwrap();
        app.simulate_window_scale_factor_change(win.into(), 1.0);
        for expires in [false, true] {
            let (base, server) = service(expires);
            let scratch = tempfile::tempdir().unwrap();
            app.update_window(win.into(), |root, _, cx| {
                root.downcast::<Player>().ok().unwrap().update(cx, |player, cx| {
                    let host = Host::configured(scratch.path(), &base, "isolated-fixture-key").unwrap();
                    player.app().host = Some(host);
                    player.start_auth_link(cx);
                })
            })
            .unwrap();
            wait(
                &mut app,
                win,
                |state| matches!(state,Link::Waiting{code,url} if code=="FIX-TUR" && url==VERIFY),
            );
            if expires {
                wait(&mut app, win, |state| {
                    matches!(state, Link::Failed { expired: true })
                });
            } else {
                app.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                    .unwrap();
                if let Some(path) = std::env::var_os("NUVIO_APP_SMOKE_DIR") {
                    app.capture_screenshot(win.into())
                        .unwrap()
                        .save(std::path::PathBuf::from(path).join("auth-link-manual-waiting.png"))
                        .unwrap();
                }
                app.update_window(win.into(), |root, _, cx| {
                    root.downcast::<Player>().ok().unwrap().update(cx, |v, cx| {
                        v.app().auth_ui.cancel_link();
                        cx.notify();
                    })
                })
                .unwrap();
                wait(&mut app, win, |state| matches!(state, Link::Idle));
            }
            server.join().unwrap();
        }
    }
}
