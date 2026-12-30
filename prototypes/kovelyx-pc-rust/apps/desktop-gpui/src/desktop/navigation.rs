//! Changing the page: the tabs, the back stack and what each move leaves behind.
use super::*;

impl Desktop {
    /// What the pointer was over is not there any more.
    fn leave_pointer(&mut self) {
        self.preview.clear();
        self.hold = None;
        self.hovers = Default::default();
    }
    /// The new page is drawn for the first time. Until now the pointer still moved over the old one, and
    /// a poster there would open its preview over this page.
    pub(super) fn arrive(&mut self) {
        if std::mem::take(&mut self.unseen) {
            self.leave_pointer();
        }
    }
    pub(super) fn navigate(&mut self, page: Page, push: bool) {
        if !matches!(&page, Page::LibraryExtras(library::Screen::Editor(_))) {
            self.collection_draft = None;
        }

        if matches!(self.page, Page::Party) {
            self.party.leave_page();
            self.fields.party_code.clear();
        }
        if matches!(self.page, Page::Streams { .. })
            && let Some(data) = self.data.clone()
        {
            rt().spawn(async move { data.forget_usenet_ahead(streams::AHEAD).await });
        }
        self.native_settings.home_display_editor = None;
        self.fields.home_display_name.clear();
        self.presence.end();
        self.auto_stream = None;
        self.poster_width_options = false;
        self.zoom = None;
        self.leave_pointer();
        self.unseen = true;
        self.page_mover = Default::default();
        self.dropdown.close();
        self.library_manager = None;
        self.collection_delete = None;
        if !matches!(page, Page::Section(Section::Home)) {
            self.resume_launch.leave_home();
            if matches!(self.page, Page::Section(Section::Home)) {
                self.home.leave_hero_slot();
            }
            self.home.cancel_trailers();
        }
        if matches!(self.page, Page::Auth) && !matches!(page, Page::Auth) {
            self.auth_ui.cancel_link();
            self.auth_ui.revealed = false;
            self.auth_ui.blur_pending = false;
            self.fields.password.clear();
        }
        if self.home.continue_resume.as_ref().is_some_and(|resume| {
            !matches!(&page, Page::Streams{meta,video,..} if meta.id == resume.parent && *video == resume.video)
        }) {
            self.home.continue_resume = None;
        }
        self.cancel();
        self.fields.metadata_key.clear();
        if !matches!(&page,Page::Setting(name) if name=="Media servers") {
            self.fields.server_address.clear();
            self.fields.server_username.clear();
            self.fields.server_password.clear();
        }

        if !matches!(&page, Page::Setting(name) if settings::usenet::is(name)) {
            self.native_settings.usenet = Default::default();
        }

        // A title that was still loading is not a page to come back to.
        if push && !matches!(self.page, Page::Opening(_)) {
            if self.back.len() >= 16 {
                self.back.remove(0);
            }
            self.back.push(self.page.clone());
            self.keep_title();
        }
        self.forget_titles();
        self.comments = Default::default();
        self.fields.focus = None;
        self.fields.marked = None;
        self.switcher.close();
        if shell::main_tab(&page).is_none() {
            self.topbar_hovered = false;
        }
        self.details_menu = false;
        self.details_ui = Default::default();
        self.tip = Default::default();
        self.shuffle = None;
        self.series_ui.season_menu = None;
        self.notice = None;
        self.panes.clear();
        self.page_scroll = gpui::ScrollHandle::new();
        self.stream_results.invalidate();
        self.stream_groups.clear();
        self.stream_search = None;
        self.stream_fetch = Default::default();
        self.page = page
    }
}

impl Player {
    fn show_home(&mut self, cx: &mut Context<Self>) {
        self.revisit_home();
        self.refresh_home(false, cx);
        self.schedule_home_rotation(cx);
        self.follow_tracking_source();
        self.check_premieres(Duration::from_secs(5), cx);
    }
    pub(super) fn section(&mut self, s: Section, cx: &mut Context<Self>) {
        self.end_home_preview(cx);
        let a = self.app();
        let Some(d) = a.data.clone() else { return };
        a.navigate(Page::Section(s), false);
        a.back.clear();
        a.addons.clear();
        // A tab keeps what it showed; only what changed since then is read again.
        match s {
            Section::Home => self.show_home(cx),
            Section::Search => {
                a.discovery.open();
                self.resume_search(cx)
            }
            Section::Library => self.refresh_library(cx),
            Section::Addons => {
                settings::addons::load(self, cx);
                self.job(async move { d.addon_list() }, cx, |v, rows, _| {
                    v.app().addons = rows
                })
            }
            Section::Settings => cx.notify(),
        }
    }

    /// `handleRootTabClick`: the selected tab goes back to its top, and from a page of Settings
    /// one step back.
    pub(super) fn tab_click(&mut self, tab: Section, cx: &mut Context<Self>) {
        let a = self.app();
        if shell::main_tab(&a.page) != Some(tab) {
            return self.section(tab, cx);
        }
        match (&a.page, tab) {
            (Page::Section(Section::Home), Section::Home) => {
                let top = a.home.scroll.clone();
                self.scroll_to_top(top, cx);
            }
            (Page::Section(Section::Search), Section::Search) => {
                a.fields.focus_on(Field::Search);
                let top = a.search_scroll.clone();
                self.scroll_to_top(top, cx);
                cx.notify();
            }
            (Page::Section(Section::Library), Section::Library) => {
                let top = a.library_scroll.clone();
                self.scroll_to_top(top, cx);
            }
            (Page::Section(Section::Settings), Section::Settings) => {
                if a.fields.settings_search.is_empty() {
                    for top in a.panes.all() {
                        self.scroll_to_top(top, cx);
                    }
                } else {
                    a.fields.settings_search.clear();
                    a.fields.focus = None;
                    cx.notify();
                }
            }
            (_, Section::Settings) => self.back_screen(cx),
            _ => self.section(tab, cx),
        }
    }

    pub(super) fn back_screen(&mut self, cx: &mut Context<Self>) {
        if self.editor_back(cx) {
            return;
        }
        if matches!(self.app().page, Page::Section(Section::Addons)) {
            settings::addons_back(self, cx);
            return;
        }
        let a = self.app();
        if let Some(p) = a.back.pop() {
            let home = matches!(p, Page::Section(Section::Home));
            let restored = match &p {
                Page::Details(m) => {
                    let kept = a.kept_title(m);
                    if kept.is_none() {
                        a.season = series::initial_season(m, None);
                        a.series_ui = Default::default();
                        a.description_expanded = false;
                        a.details = Default::default();
                        a.saved = false;
                    }
                    a.data.clone().map(|data| (data, m.clone(), kept))
                }
                _ => None,
            };
            a.navigate(p, false);
            self.rejoin_streams(cx);
            settings::usenet::resume(self, cx);
            if home {
                self.show_home(cx);
            } else if library::saved::shown_on(&self.app().page) {
                self.refresh_library(cx)
            } else if matches!(
                self.app().page,
                Page::LibraryExtras(library::Screen::Downloads(_))
            ) {
                self.refresh_downloads();
                cx.notify();
            } else if let Some((data, title, kept)) = restored {
                self.restore_title(kept, cx);
                self.job(
                    async move {
                        let saved = data.is_saved(&title.kind, &title.id)?;
                        Ok((saved, data.details_state(&title)?))
                    },
                    cx,
                    |v, (saved, state), _| {
                        let a = v.app();
                        a.saved = saved;
                        a.details = state;
                    },
                );
            }
        } else if matches!(a.page,Page::Section(s) if s!=Section::Home) {
            self.section(Section::Home, cx)
        } else {
            a.fields.focus = None
        }
        cx.notify()
    }
}
