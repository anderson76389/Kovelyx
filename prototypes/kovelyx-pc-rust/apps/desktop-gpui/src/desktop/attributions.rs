//! Offline credits. No browser, telemetry or network activity is initiated by opening this page.
use super::*;
use gpui::{FontWeight, Role};
#[cfg(test)]
const PUBLIC_LICENSE: &str = include_str!("../../../../LICENSE");
type Credit = (&'static str, &'static str, Option<&'static str>, &'static str);
const DATA: &[Credit] = &[
    ("tmdb", "TMDB", None, "https://www.themoviedb.org"),
    ("trakt", "Trakt", None, "https://trakt.tv"),
    ("simkl", "Simkl", None, "https://simkl.com"),
    ("premiumize", "Premiumize", None, "https://www.premiumize.me"),
    ("torbox", "TorBox", None, "https://torbox.app"),
    ("mdblist", "MDBList", None, "https://mdblist.com"),
    ("introdb", "IntroDB", None, "https://introdb.app/"),
    (
        "imdb",
        "IMDb",
        None,
        "https://developer.imdb.com/non-commercial-datasets/",
    ),
];
const APP: Credit = (
    "nuvio",
    "Nuvio",
    Some("nuvio"),
    "https://github.com/NuvioMedia/NuvioDesktop",
);
const BASE: Credit = (
    "nuvio_rs",
    "Nuvio-rs (haaihond, kernexshadow)",
    Some("nuvio"),
    "https://github.com/haaihond/NuvioDesktop-rs",
);
const MPV: Credit = (
    "mpv",
    "mpv / libmpv",
    Some("mpv"),
    "https://github.com/mpv-player/mpv",
);
const USENET: Credit = (
    "usenet",
    "Nuvio Usenet engine",
    Some("usenet"),
    "https://github.com/NuvioMedia/nuvio-usenet-engine",
);
fn res(cx: &Context<Player>, name: &str, fallback: &'static str) -> &'static str {
    crate::locale::resource(cx, &format!("settings_licenses_attributions_{name}"), fallback)
}
fn group(cx: &Context<Player>, k: &str, fallback: &'static str) -> Div {
    muted(res(cx, &format!("section_{k}"), fallback))
        .mt_3()
        .text_size(px(13.))
        .font_weight(FontWeight::BOLD)
}
fn credit((k, title, license, url): Credit, cx: &Context<Player>) -> Stateful<Div> {
    let title = res(cx, &format!("{k}_title"), title);
    let mut body = col()
        .gap(px(4.))
        .flex_1()
        .min_w_0()
        .child(
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(muted(res(cx, &format!("{k}_body"), "")));
    if let Some(l) = license {
        body = body.child(muted(res(cx, &format!("{l}_license"), "")))
    }
    row()
        .id(k)
        .reach(cx)
        .role(Role::Button)
        .aria_label(format!("{title}: {url}"))
        .cursor_pointer()
        .px_4()
        .py_3()
        .rounded(px(18.))
        .bg(rgb(0x1b1b1b))
        .hover(|x| x.bg(rgb(0x292929)))
        .focus_visible(|x| x.border_1().border_color(rgb(0xffffff)))
        .child(body.child(div().text_sm().text_color(rgb(0x9acae4)).child(url)))
        .child("↗")
        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
}
pub(super) fn screen(mut p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    p = p
        .child(group(cx, "app", "App license"))
        .child(credit(APP, cx))
        .child(credit(BASE, cx))
        .child(group(cx, "data", "Data & services"));
    for c in DATA {
        p = p.child(credit(*c, cx))
    }
    p = p.child(group(cx, "playback", "Playback")).child(credit(MPV, cx));
    if a.data.as_ref().is_some_and(|d| d.engines.usenet.installed()) {
        p = p.child(credit(USENET, cx))
    }
    p.child(group(cx, "ui", "UI libraries")).child(settings_row(
        "gpui-license",
        "GPUI",
        "The native Rust graphics and windowing framework (Apache-2.0).",
        "↗",
        cx,
        |_, cx| cx.open_url("https://github.com/zed-industries/gpui"),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_links_are_const_https_and_the_exact_license_is_bundled() {
        for (_, _, _, uri) in DATA.iter().copied().chain([APP, BASE, MPV, USENET]) {
            let u = url::Url::parse(uri).unwrap();
            assert_eq!(u.scheme(), "https");
            assert!(u.has_host() && u.query().is_none() && u.fragment().is_none() && u.username().is_empty())
        }
        assert!(
            PUBLIC_LICENSE.contains("Version 3, 29 June 2007")
                && PUBLIC_LICENSE.contains("17. Interpretation of Sections 15 and 16.")
        );
    }
}
