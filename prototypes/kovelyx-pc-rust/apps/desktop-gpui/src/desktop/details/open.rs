//! Opening a title and the two actions of its page that write to the profile.
use crate::desktop::*;
use crate::locale::tr;
use gpui::{Div, FontWeight, Role, div, px, rgb};

const TEXT: f32 = 1.08;

type Check = Arc<dyn Fn(&Data) -> Result<()> + Send + std::marker::Sync>;

/// Why a title did not open.
#[derive(Clone)]
enum Failure {
    /// The page it was opened from changed in the meantime.
    Stale(String),
    /// Nothing the profile uses knows titles like this one.
    Unknown,
    Unanswered,
}

/// A page stays this long for the details of the title that was chosen on it.
const PATIENCE: Duration = Duration::from_millis(150);

/// A title whose details are on their way (`DetailsView`'s loading and error states).
#[derive(Clone)]
pub(in crate::desktop) struct Opening {
    kind: String,
    id: String,
    check: Option<Check>,
    failure: Option<Failure>,
}

impl Opening {
    pub(in crate::desktop) fn id(&self) -> &str {
        &self.id
    }
}

static OPENINGS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Player {
    pub(in crate::desktop) fn open_details(&mut self, kind: String, id: String, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(d) = a.data.clone() else { return };
        if kind == "collection"
            && let Some(collection) = d.server_collection(&id, &a.title_on_home(&id))
        {
            self.job(
                async move { d.page(collection, "", None, 0).await },
                cx,
                |v, rail, cx| {
                    v.open_catalog(rail, cx);
                },
            );
            return;
        }
        let mut check: Option<Check> = None;
        if let Page::LibraryExtras(library::Screen::Folder(folder)) = &a.page
            && id.starts_with("tmdb:")
            && let Some(owner) = folder.tmdb_card_owner(&kind, &id)
        {
            check = Some(Arc::new(move |data| owner.check_card(data)));
        }
        // The card may be older than the list it is in. Then there is nothing to open.
        if let Some(Err(stale)) = check.as_ref().map(|check| check(&d)) {
            a.notice = Some(stale);
            cx.notify();
            return;
        }
        self.load_details(kind, id, check, cx);
    }

    /// Asks for the details of a title, whose page then takes the place of this one. The page it is
    /// opened from stays until they come, unless that takes a while: then there is a wait to see.
    fn load_details(&mut self, kind: String, id: String, check: Option<Check>, cx: &mut Context<Self>) {
        let a = self.app();
        let Some(d) = a.data.clone() else { return };
        let token = OPENINGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let waiting = Opening {
            kind: kind.clone(),
            id: id.clone(),
            check: check.clone(),
            failure: None,
        };
        // Asked for again after a failure, the wait takes the place of the message.
        if matches!(a.page, Page::Opening(_)) {
            a.page = Page::Opening(Arc::new(waiting.clone()));
        }
        let mut work = rt().spawn(async move {
            let valid = |data: &Data| match &check {
                Some(check) => check(data).map_err(Failure::Stale),
                None => Ok(()),
            };
            valid(&d)?;
            let m = d.meta(&kind, &id).await.map_err(|_| {
                if d.explains(&kind, &id) {
                    Failure::Unanswered
                } else {
                    Failure::Unknown
                }
            })?;
            valid(&d)?;
            d.visit_title();
            let read = || -> Result<_> {
                Ok((d.is_saved(&m.kind, &m.id)?, d.details_state(&m)?))
            };
            let (saved, state) = read().map_err(Failure::Stale)?;
            Ok((m, saved, state))
        });
        let handle = work.abort_handle();
        if let Some((_, before)) = a.details_ui.opening.replace((token, handle.clone())) {
            before.abort();
        }
        cx.spawn(async move |this, cx| {
            // Whoever left the page it is opened from does not want it any more.
            let wanted = |v: &mut Player| {
                let opening = v.app().details_ui.opening.as_ref();
                opening.is_some_and(|(asked, _)| *asked == token)
            };
            let mut patience = cx.background_executor().timer(PATIENCE).fuse();
            let answer = futures::select_biased! {
                answer = (&mut work).fuse() => Some(answer),
                _ = patience => None,
            };
            let answer = match answer {
                Some(answer) => answer,
                None => {
                    let waits = this.update(cx, |v, cx| {
                        let waits = wanted(v);
                        let a = v.app();
                        if waits && !matches!(a.page, Page::Opening(_)) {
                            a.details_ui.opening = None;
                            a.navigate(Page::Opening(Arc::new(waiting.clone())), true);
                            a.details_ui.opening = Some((token, handle));
                            cx.notify();
                        }
                        waits
                    });
                    if !waits.unwrap_or(false) {
                        return;
                    }
                    work.await
                }
            };
            let _ = this.update(cx, |v, cx| {
                if !wanted(v) {
                    return;
                }
                let a = v.app();
                a.details_ui.opening = None;
                let waited = matches!(a.page, Page::Opening(_));
                match answer {
                    Ok(Ok((m, saved, state))) => v.show_title(m, saved, state, !waited, cx),
                    failed => {
                        let failure = match failed {
                            Ok(Err(failure)) => failure,
                            _ => Failure::Unanswered,
                        };
                        let page = Page::Opening(Arc::new(Opening {
                            failure: Some(failure),
                            ..waiting
                        }));
                        if waited {
                            a.page = page;
                        } else {
                            a.navigate(page, true);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows the page of a title. `push` leaves the current page behind it, and without it the
    /// title's page takes that page's place.
    pub(in crate::desktop) fn show_title(
        &mut self,
        m: MetaDetails,
        saved: bool,
        state: services::details::DetailsState,
        push: bool,
        cx: &mut Context<Self>,
    ) {
        let a = self.app();
        let season = series::initial_season(&m, state.target.as_deref());
        let page = Page::Details(Arc::new(m));
        if push {
            a.navigate(page, true);
        } else {
            a.page = page;
        }
        a.season = season;
        a.series_ui = Default::default();
        a.series_ui.reveal_target.set(true);
        a.saved = saved;
        a.details = state;
        a.description_expanded = false;
        a.details_menu = false;
        self.title_shown(cx);
    }

    pub(in crate::desktop) fn set_title_watched(
        &mut self,
        m: Arc<MetaDetails>,
        episode: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.app().data.clone() else { return };
        self.job(
            async move {
                let ep = if let Some(id) = episode.as_deref() {
                    Some(
                        m.videos
                            .iter()
                            .find(|e| e.id == id)
                            .ok_or("Episode unavailable.")?,
                    )
                } else {
                    None
                };
                d.toggle_title_watched(&m, ep)
            },
            cx,
            |v, state, _| v.app().details = state,
        )
    }

    pub(in crate::desktop) fn toggle_saved(&mut self, m: Arc<MetaDetails>, cx: &mut Context<Self>) {
        let saved = self.app().saved;
        self.toggle_library(LibraryItem::from_details(&m, services::now()), saved, cx);
    }
}

/// The title's page before there is a title: a wait, or what went wrong.
pub(in crate::desktop) fn screen(opening: &Opening, a: &Desktop, height: f32, cx: &Context<Player>) -> Div {
    let page = div()
        .w_full()
        .h(px(height))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(32.));
    let Some(failure) = &opening.failure else {
        return page.child(toast::indicator("title-opening", 48., Duration::ZERO, a));
    };
    let message = match failure {
        Failure::Stale(message) => message.clone(),
        Failure::Unknown => tr(
            cx,
            "details_no_addon_meta",
            "No addon provides meta for this content.",
        )
        .to_owned(),
        Failure::Unanswered => tr(
            cx,
            "details_load_failed_all_addons",
            "Could not load details from any addon.",
        )
        .to_owned(),
    };
    let message = network::missing(a, cx).map_or(message, |(_, message)| message.to_owned());
    let palette = shell::colors(a);
    let retry = tr(cx, "action_retry", "Retry");
    page.child(
        div()
            .lines(18. * TEXT, 24. * TEXT)
            .font_weight(FontWeight::SEMIBOLD)
            .child(tr(cx, "details_failed_to_load", "Failed to load")),
    )
    .child(
        div()
            .lines(14. * TEXT, 20. * TEXT)
            .text_color(rgb(0x969ca3))
            .text_center()
            .child(message),
    )
    .child(
        div()
            .id("title-retry")
            .role(Role::Button)
            .aria_label(retry)
            .reach(cx)
            .cursor_pointer()
            .mt(px(16.))
            .min_h(px(40.))
            .px(px(24.))
            .flex()
            .items_center()
            .rounded_full()
            .bg(rgb(palette.secondary.to_rgb_u32()))
            .text_color(rgb(palette.on_secondary.to_rgb_u32()))
            .text_size(px(14. * TEXT))
            .font_weight(FontWeight::SEMIBOLD)
            .focus_visible(|s| s.border_2().border_color(rgb(palette.focus_ring.to_rgb_u32())))
            .child(retry)
            .on_click(cx.listener(|v, _, _, cx| {
                v.look_at_network(false, cx);
                let Page::Opening(opening) = &v.app().page else {
                    return;
                };
                let Opening { kind, id, check, .. } = opening.as_ref().clone();
                v.load_details(kind, id, check, cx);
            })),
    )
}
