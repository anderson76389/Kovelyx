//! Settings → About → Supporters & contributors (`SupportersContributorsPage.svelte`): the membership
//! of the account, and the people who build and support the app.
use super::controls::{Dialog, fill, say, words};
use super::*;
use crate::{locale_format::Arg, services::membership::Supporter};
use gpui::{AnyElement, ObjectFit, Rgba, rgba, svg};
use nuvio_sync::membership::{MemberAccess, MemberTier, MembershipOverview};

pub(super) const ROUTE: &str = "Supporters & contributors";
const MANAGE: &str = "https://www.patreon.com/settings/memberships";
const DONATE: &str = "https://nuvio.tv/support";
const INK: u32 = 0xf6f7f9;
const GROUND: u32 = 0x07080b;
const HAIRLINE: u32 = 0x252a2a8c;

#[derive(Default)]
pub(in crate::desktop) struct Ui {
    overview: Option<MembershipOverview>,
    refreshing: bool,
    /// The last try to read it did not work.
    failed: bool,
    supporters_first: bool,
    supporters: People,
    /// The one whose details are shown.
    open: Option<Supporter>,
}
#[derive(Default)]
enum People {
    #[default]
    Loading,
    Failed(&'static str),
    There(Vec<Supporter>),
}

pub(super) fn load(v: &mut Player, cx: &mut Context<Player>) {
    v.app().native_settings.supporters = Ui::default();
    v.read_membership(false, cx);
    v.read_supporters(cx);
}

impl Player {
    /// Reads what the page says about the membership. Asked `again`, what it includes is too.
    fn read_membership(&mut self, again: bool, cx: &mut Context<Self>) {
        let accounts = self.cloud();
        let a = self.app();
        let Some(data) = a.data.clone() else { return };
        a.native_settings.supporters.refreshing = again;
        let opening = std::sync::Arc::downgrade(&data.db);
        let read = rt().spawn(async move {
            let Some(accounts) = accounts else {
                return (Ok(MembershipOverview::default()), false);
            };
            let changed = again && data.verify_membership(&accounts, true).await;
            (data.membership_overview(&accounts).await, changed)
        });
        cx.spawn(async move |this, cx| {
            let Ok((overview, changed)) = read.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                let Some(a) = v.desktop.as_mut() else { return };
                if a.data
                    .as_ref()
                    .is_none_or(|data| !opening.ptr_eq(&std::sync::Arc::downgrade(&data.db)))
                {
                    return;
                }
                let ui = &mut a.native_settings.supporters;
                ui.refreshing = false;
                ui.failed = overview.is_err();
                if let Ok(overview) = overview {
                    ui.overview = Some(overview);
                }
                if changed {
                    v.read_looks(cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// The themes follow what the membership includes.
    pub(in crate::desktop) fn membership_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(data) = self.app().data.as_mut()
            && let Ok(theme) = service::ThemeProfile::load(&data.db, data.profile)
        {
            data.theme = theme;
            cx.notify();
        }
    }
    fn read_supporters(&mut self, cx: &mut Context<Self>) {
        self.app().native_settings.supporters.supporters = People::Loading;
        let read = rt().spawn(crate::services::membership::supporters());
        cx.spawn(async move |this, cx| {
            let people = match read.await {
                Ok(Ok(people)) => People::There(people),
                Ok(Err(why)) => People::Failed(why),
                Err(_) => People::Failed("community_error_unable_load_supporters"),
            };
            let _ = this.update(cx, |v, cx| {
                if let Some(a) = v.desktop.as_mut() {
                    a.native_settings.supporters.supporters = people;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}

pub(super) fn screen(p: Div, a: &Desktop, cx: &Context<Player>) -> Div {
    p.child(membership(a, cx)).child(tabs(a, cx)).child(people(a, cx))
}

/// A round button of the card, filled or only its text.
fn button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    filled: Option<(Rgba, Rgba)>,
    cx: &Context<Player>,
    run: impl Fn(&mut Player, &mut Context<Player>) + 'static,
) -> AnyElement {
    let button = words(14., 20.)
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .flex_none()
        .rounded_full()
        .border_2()
        .border_color(rgba(0))
        .map(|s| match filled {
            Some((fill, ink)) => s
                .px(px(20.))
                .around(10.)
                .bg(fill)
                .text_color(ink)
                .font_weight(FontWeight::SEMIBOLD),
            None => s
                .px(px(14.))
                .around(8.)
                .text_color(rgba(0xffffffa6))
                .font_weight(FontWeight::MEDIUM),
        })
        .child(label);
    if !enabled {
        return button.opacity(0.5).into_any_element();
    }
    button
        .reach(cx)
        .cursor_pointer()
        .when(filled.is_none(), |s| {
            s.hover(|s| s.bg(rgba(0xffffff0f)).text_color(rgb(INK)))
        })
        .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
        .on_click(cx.listener(move |v, _, _, cx| run(v, cx)))
        .into_any_element()
}

fn membership(a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.supporters;
    let card = div()
        .w_full()
        .overflow_hidden()
        .rounded(px(16.))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgb(GROUND))
        .text_color(rgb(INK));
    let main = || div().px(px(28.)).py(px(32.)).flex().flex_col().gap(px(10.));
    let title = |key: &str| {
        words(22., 28.)
            .font_weight(FontWeight::SEMIBOLD)
            .child(say(cx, key))
    };
    let body = |key: &str| {
        words(14., 21.)
            .max_w(px(620.))
            .text_color(rgba(0xffffffa6))
            .child(say(cx, key))
    };
    let actions = |all: Vec<AnyElement>| {
        div()
            .mt(px(12.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .children(all)
    };
    let refresh = || {
        let label = if ui.refreshing {
            "community_membership_refreshing"
        } else {
            "community_membership_refresh"
        };
        button(
            "membership-refresh",
            say(cx, label),
            !ui.refreshing,
            None,
            cx,
            |v, cx| v.read_membership(true, cx),
        )
    };
    let view = |key: &str, address: &'static str| {
        let look = Some((rgb(INK), rgb(GROUND)));
        button("membership-view", say(cx, key), true, look, cx, move |_, cx| {
            cx.open_url(address)
        })
    };
    let failed = || {
        let failed = ui.failed.then(|| say(cx, "community_membership_unable_load"));
        failed.map(|text| words(13., 18.).down(4.).text_color(rgb(0xff9e9e)).child(text))
    };
    let Some(overview) = &ui.overview else {
        if !ui.failed {
            let turning = toast::indicator("membership-loading", 28., Duration::ZERO, a);
            return card.child(
                main()
                    .min_h(px(190.))
                    .items_center()
                    .justify_center()
                    .child(turning),
            );
        }
        return card.child(
            main()
                .child(title("community_membership_title"))
                .child(body("community_membership_unable_load"))
                .child(actions(vec![refresh()])),
        );
    };
    let granted = overview.has_active_grant || overview.active;
    let connected = overview.provider_connected && !overview.has_active_grant;
    if overview.subscription_active || granted && !connected {
        let tier = if overview.subscription_active {
            overview.membership_level
        } else {
            overview.grant_tier
        };
        let tier = tier.or(overview.tier).unwrap_or(MemberTier::Supporter);
        let (label, address) = if overview.subscription_active {
            ("community_membership_manage", MANAGE)
        } else {
            ("community_view_supporter_membership", DONATE)
        };
        let since = overview.supporter_since.as_ref().map(|since| day(since, cx));
        let since = since.map(|since| {
            let text = fill(cx, "community_membership_supporter_since", &[Arg::Text(&since)]);
            words(14., 20.).text_color(rgba(0xffffff85)).child(text)
        });
        let foot = div()
            .px(px(28.))
            .py(px(20.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(refresh())
            .child(view(label, address));
        return card
            .child(
                main()
                    .child(headline(tier, cx))
                    .children(since)
                    .children(failed()),
            )
            .child(div().h(px(1.)).bg(rgba(0xffffff14)))
            .child(foot);
    }
    if connected {
        return card.child(
            main()
                .child(title("community_membership_connected_title"))
                .child(body("community_membership_connected_description"))
                .children(failed())
                .child(actions(vec![
                    refresh(),
                    view("community_view_supporter_membership", DONATE),
                ])),
        );
    }
    let main = main()
        .child(title("community_membership_title"))
        .child(body("community_membership_description"))
        .children(failed())
        .child(actions(vec![view("community_view_supporter_membership", DONATE)]));
    card.child(main.children(ui.failed.then(|| actions(vec![refresh()]))))
}
/// "You're a Supporter. Thank you.", the tier in its colours.
fn headline(tier: MemberTier, cx: &Context<Player>) -> Div {
    let name = match tier {
        MemberTier::Supporter => "community_membership_tier_supporter",
        MemberTier::SupporterPlus => "community_membership_tier_supporter_plus",
    };
    words(24., 30.)
        .flex()
        .flex_wrap()
        .gap(px(7.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(say(cx, "community_membership_you_are"))
        .child(
            div()
                .flex()
                .child(member_badge::swept(say(cx, name), tier, div()))
                .child("."),
        )
        .child(say(cx, "community_membership_thank_you"))
}

/// `formatDonationDate`: "Feb 3, 2026", or what came when it is no date.
fn day(raw: &str, cx: &gpui::App) -> String {
    const MONTHS: [&str; 12] = [
        "community_month_jan",
        "community_month_feb",
        "community_month_mar",
        "community_month_apr",
        "community_month_may",
        "community_month_jun",
        "community_month_jul",
        "community_month_aug",
        "community_month_sep",
        "community_month_oct",
        "community_month_nov",
        "community_month_dec",
    ];
    let date = raw.split('T').next().unwrap_or_default();
    let parts: Vec<_> = date.split('-').collect();
    let read = || {
        let [year, month, day] = parts[..] else {
            return None;
        };
        let month = month.parse::<usize>().ok()?.checked_sub(1)?;
        let day = day.parse::<u32>().ok()?;
        Some(format!("{} {day}, {year}", say(cx, MONTHS.get(month)?)))
    };
    read().unwrap_or_else(|| raw.to_owned())
}

fn community_card(a: &Desktop) -> Div {
    let card = shell::colors(a).background_card.to_rgb_u32();
    div()
        .w_full()
        .rounded(px(16.))
        .border_1()
        .border_color(rgba(HAIRLINE))
        .bg(rgba(card << 8 | 217))
}
fn tabs(a: &Desktop, cx: &Context<Player>) -> Div {
    let accent = shell::colors(a).secondary.to_rgb_u32();
    let supporters = a.native_settings.supporters.supporters_first;
    let tab = |id: &'static str, key: &str, chosen: bool, second: bool| {
        let label = say(cx, key);
        words(15., 22.)
            .id(id)
            .role(Role::Tab)
            .aria_label(label)
            .aria_selected(chosen)
            .flex_1()
            .px(px(14.))
            .around(10.)
            .rounded_full()
            .border_2()
            .border_color(rgba(0))
            .text_center()
            .reach(cx)
            .cursor_pointer()
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .map(|s| {
                if chosen {
                    s.bg(rgba(accent << 8 | 36))
                        .text_color(rgb(accent))
                        .font_weight(FontWeight::SEMIBOLD)
                } else {
                    s.bg(rgba(dialog::TEXT << 8 | 20))
                        .text_color(rgb(dialog::TEXT_SECONDARY))
                        .font_weight(FontWeight::MEDIUM)
                }
            })
            .on_click(cx.listener(move |v, _, _, cx| {
                v.app().native_settings.supporters.supporters_first = second;
                cx.notify();
            }))
            .child(label)
    };
    community_card(a)
        .p(px(10.))
        .flex()
        .gap(px(10.))
        .child(tab(
            "contributors",
            "community_tab_contributors",
            !supporters,
            false,
        ))
        .child(tab("supporters", "community_tab_supporters", supporters, true))
}

/// A list that has nothing to show yet: what it waits for, or why there is none.
fn state(
    title: Option<&'static str>,
    text: &'static str,
    first: Option<Div>,
    last: Option<AnyElement>,
) -> Div {
    words(14., 20.)
        .px(px(16.))
        .around(24.)
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .text_center()
        .text_color(rgb(dialog::TEXT_SECONDARY))
        .children(first)
        .children(title.map(|title| {
            words(16., 22.)
                .text_color(rgb(dialog::TEXT))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title)
        }))
        .child(text)
        .children(last)
}
fn people(a: &Desktop, cx: &Context<Player>) -> Div {
    let ui = &a.native_settings.supporters;
    let card = community_card(a).px(px(10.)).py(px(6.));
    let colors = shell::colors(a);
    let filled = (
        rgb(colors.secondary.to_rgb_u32()),
        rgb(colors.on_secondary.to_rgb_u32()),
    );
    if !ui.supporters_first {
        // The release has no address for them either.
        return card.child(state(
            Some(say(cx, "community_load_contributors_failed")),
            say(cx, "community_error_unable_load_contributors"),
            None,
            Some(button(
                "people-retry",
                say(cx, "action_retry"),
                true,
                Some(filled),
                cx,
                |_, cx| cx.notify(),
            )),
        ));
    }
    let people = match &ui.supporters {
        People::Loading => {
            let turning = toast::indicator("people-loading", 26., Duration::ZERO, a);
            return card.child(state(
                None,
                say(cx, "community_loading_supporters"),
                Some(turning),
                None,
            ));
        }
        People::Failed(why) => {
            let retry = button(
                "people-retry",
                say(cx, "action_retry"),
                true,
                Some(filled),
                cx,
                |v, cx| v.read_supporters(cx),
            );
            let title = say(cx, "community_load_supporters_failed");
            return card.child(state(Some(title), say(cx, why), None, Some(retry)));
        }
        People::There(people) if people.is_empty() => {
            return card.child(state(None, say(cx, "community_empty_supporters"), None, None));
        }
        People::There(people) => people,
    };
    let row = |(i, one): (usize, &Supporter)| {
        let opened = one.clone();
        let quiet = |text: String| {
            words(12., 16.)
                .truncate()
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(text)
        };
        let since = one.since.as_ref().map(|since| quiet(day(since, cx)));
        div()
            .id(("supporter", i))
            .role(Role::Button)
            .aria_label(one.name.clone())
            .w_full()
            .px(px(4.))
            .py(px(6.))
            .flex()
            .items_center()
            .gap(px(14.))
            .rounded(px(18.))
            .border_2()
            .border_color(rgba(0))
            .reach(cx)
            .cursor_pointer()
            .hover(|s| s.bg(rgba(0xffffff0d)))
            .focus_visible(|s| s.border_color(rgb(dialog::TEXT)))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.app().native_settings.supporters.open = Some(opened.clone());
                v.ask_until(details, |v, _| v.app().native_settings.supporters.open = None, cx);
            }))
            .child(portrait(one, 54., 18., a))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        words(16., 22.)
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(one.name.clone()),
                    )
                    .child(quiet(one.level.clone()))
                    .children(since),
            )
            .child(
                svg()
                    .path("material:link")
                    .size(px(22.))
                    .flex_none()
                    .text_color(rgb(dialog::TEXT_SECONDARY)),
            )
    };
    card.child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .children(people.iter().enumerate().map(row)),
    )
}
/// The picture of somebody, or the first letter of the name.
fn portrait(one: &Supporter, size: f32, letter: f32, a: &Desktop) -> Div {
    let images = a.data.as_ref().and_then(|data| data.images.as_ref());
    let picture = images.zip(one.picture.as_ref()).map(|(images, picture)| {
        a.artwork
            .fitted(images.clone(), picture.clone(), 160, size / 2., ObjectFit::Cover)
            .size_full()
            .into_any_element()
    });
    let first = one
        .name
        .chars()
        .next()
        .map(|first| first.to_uppercase().to_string());
    let first = first.unwrap_or_default().into_any_element();
    words(letter, letter * 1.4)
        .boxed()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded_full()
        .bg(rgba(dialog::TEXT << 8 | 31))
        .font_weight(FontWeight::SEMIBOLD)
        .child(picture.unwrap_or(first))
}
/// `CommunityDetailsDialog`.
fn details(a: &Desktop, cx: &Context<Player>) -> Dialog {
    let Some(one) = &a.native_settings.supporters.open else {
        return Dialog::default();
    };
    let content = div()
        .flex()
        .items_center()
        .gap(px(16.))
        .child(portrait(one, 72., 24., a))
        .child(
            words(12., 16.)
                .text_color(rgb(dialog::TEXT_SECONDARY))
                .child(one.level.clone()),
        );
    Dialog {
        title: one.name.clone(),
        message: one
            .since
            .as_ref()
            .map_or_else(String::new, |since| day(since, cx)),
        extra: Some(content.into_any_element()),
        bare: true,
        ..Default::default()
    }
}

/// Whether the membership includes themes of several colours.
pub(super) fn gradients(access: &MemberAccess) -> bool {
    access.tier.is_some()
}
