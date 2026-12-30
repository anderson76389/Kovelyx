//! Opening the streams list, following its search, and starting playback from a result.
use crate::desktop::*;

impl Player {
    pub(in crate::desktop) fn streams(&mut self, m: Arc<MetaDetails>, video: String, cx: &mut Context<Self>) {
        self.open_streams(m, video, false, cx);
    }

    /// The list with every source, whatever the profile chooses by itself (`manualSelection`).
    pub(in crate::desktop) fn streams_by_hand(
        &mut self,
        m: Arc<MetaDetails>,
        video: String,
        cx: &mut Context<Self>,
    ) {
        self.open_streams(m, video, true, cx);
    }

    fn open_streams(&mut self, m: Arc<MetaDetails>, video: String, by_hand: bool, cx: &mut Context<Self>) {
        let Some(d) = self.app().data.clone() else { return };
        let refresh = matches!(&self.app().page,Page::Streams{meta,video:playing,..} if meta.id==m.id && meta.kind==m.kind && playing==&video);
        self.clear_auto_stream();
        let a = self.app();
        a.cancel();
        // Keep the same screen when retrying. It opens before any provider answers, and Back
        // leaves it at once.
        a.navigate(
            Page::Streams {
                meta: m.clone(),
                video: video.clone(),
                rows: Vec::new(),
            },
            !refresh,
        );
        a.stream_menu = None;
        if !refresh {
            a.stream_filter = None;
            a.stream_page = Default::default();
        }
        a.stream_fetch = streams::status::FetchState::Loading;
        self.read_external_players(cx);
        let auto = if refresh || by_hand {
            None
        } else {
            self.begin_auto_choice(&m, &video)
        };
        self.follow_streams(d, m, video, refresh, auto, cx);
        self.open_kept_link(cx);
        cx.notify();
    }

    /// Back to a list whose search may still be running, or is still held.
    pub(in crate::desktop) fn rejoin_streams(&mut self, cx: &mut Context<Self>) {
        let a = self.app();
        let (Some(d), Page::Streams { meta, video, rows }) = (a.data.clone(), &a.page) else {
            return;
        };
        let (m, video) = (meta.clone(), video.clone());
        if rows.is_empty() {
            a.stream_fetch = streams::status::FetchState::Loading;
        }
        self.follow_streams(d, m, video, false, None, cx);
    }

    /// Back from the player. A start that chose its own source took the list's place
    /// (`replaceStreamRoute`), so it goes to the screen before it. Otherwise the list says where
    /// playback stopped.
    pub(in crate::desktop) fn leave_player(&mut self, cx: &mut Context<Self>) {
        let Some(a) = self.desktop.as_mut() else { return };
        let (Some(d), Page::Streams { meta, video, .. }) = (a.data.clone(), &a.page) else {
            return;
        };
        if std::mem::take(&mut a.stream_page.replaced) && !a.back.is_empty() {
            self.back_screen(cx);
            return;
        }
        let (meta, video, writes) = (meta.clone(), video.clone(), a.finishing.clone());
        cx.spawn(async move |this, cx| {
            futures::future::join_all(writes).await;
            let _ = this.update(cx, |v, cx| {
                let a = v.app();
                if matches!(&a.page, Page::Streams { meta: shown, video: playing, .. }
                    if Arc::ptr_eq(shown, &meta) && *playing == video)
                {
                    a.stream_page.resume = d
                        .resume_point(&meta, &video)
                        .map(|point| streams::Resume::new(point, None, &meta, &video));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Joins the search for the title on screen and shows each result as it arrives. Playback
    /// starting from the list does not stop it; leaving the list only stops listening.
    pub(in crate::desktop) fn follow_streams(
        &mut self,
        d: Data,
        m: Arc<MetaDetails>,
        video: String,
        force: bool,
        mut auto: Option<(u64, services::stream_policy::AutoPlay)>,
        cx: &mut Context<Self>,
    ) {
        use services::stream_policy::Choice;
        let window = self.main_window;
        let target = (Arc::downgrade(&m), video.clone(), Arc::downgrade(&d.db));
        // The first release opens once per search while the list is read.
        let mut ahead = Some((d.clone(), m.clone(), video.clone()));
        let resume = d
            .resume_point(&m, &video)
            .map(|point| streams::Resume::new(point, self.app().home.continue_resume.as_ref(), &m, &video));
        let page = &mut self.app().stream_page;
        if page.resume.is_none() && !force {
            page.provider = resume.as_ref().and_then(|resume| resume.provider.clone());
        }
        page.resume = resume;
        let arranger = d.clone();
        let search = {
            rt().spawn(async move {
                let appearance = Some(d.stream_appearance());
                (appearance, d.search_streams(&m, &video, force).await)
            })
        };
        let listener = cx.spawn(async move |this, cx| {
            let on_screen = |v: &Self| {
                v.desktop.as_ref().is_some_and(|a| {
                    matches!(&a.page, Page::Streams { meta, video, .. }
                        if target.0.ptr_eq(&Arc::downgrade(meta)) && *video == target.1)
                        && a.data
                            .as_ref()
                            .is_some_and(|d| target.2.ptr_eq(&Arc::downgrade(&d.db)))
                })
            };
            let (appearance, search) = search
                .await
                .unwrap_or_else(|_| (None, Err("The stream search was interrupted. Try again.".into())));
            let mut search = match search {
                Ok(search) => search,
                Err(error) => {
                    let _ = this.update(cx, |v, cx| {
                        if on_screen(v) {
                            let a = v.app();
                            a.auto_stream = None;
                            a.stream_fetch = streams::status::FetchState::Failed;
                            a.stream_filter = None;
                            a.notice = Some(error);
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            let mut chosen: Option<(u64, services::stream_policy::AutoPlay)> = None;
            let mut timer = auto
                .as_ref()
                .and_then(|(_, policy)| policy.timer())
                .map(|wait| cx.background_executor().timer(wait));
            let complete = loop {
                let state = arranger.with_outcomes(&search.borrow_and_update());
                let shown = window.update(cx, |_, window, cx| {
                    this.update(cx, |v, cx| {
                        if !on_screen(v) {
                            return false;
                        }
                        let idle = v.commands.is_none();
                        let a = v.app();
                        a.native_settings.stream_appearance = appearance;
                        a.show_streams(&state, window);
                        if idle
                            && !a.opens_something()
                            && streams::usenet_answered(&state)
                            && let Some((data, meta, video)) = ahead.take()
                        {
                            rt().spawn(async move { streams::open_ahead(data, meta, video).await });
                        }
                        cx.notify();
                        true
                    })
                });
                if !matches!(shown, Ok(Ok(true))) {
                    return;
                }
                chosen = chosen.filter(|(ticket, _)| {
                    let starting = this.update(cx, |v, _| v.is_starting(*ticket));
                    starting.unwrap_or_default()
                });
                if let Some((_, policy)) = &chosen
                    && let Choice::Play(rows) = policy.on_results(&state)
                {
                    let _ = this.update(cx, |v, _| v.add_matches(rows));
                }
                let mut choice = auto
                    .as_ref()
                    .map_or(Choice::Wait, |(_, policy)| policy.on_results(&state));
                if choice == Choice::Wait {
                    if state.settled() {
                        break true;
                    }
                    let changed = std::pin::pin!(search.changed());
                    let wake = match timer.as_mut() {
                        Some(due) => futures::future::select(changed, due).await,
                        None => match changed.await {
                            Ok(()) => continue,
                            Err(_) => break state.complete,
                        },
                    };
                    match wake {
                        futures::future::Either::Left((Ok(()), _)) => continue,
                        futures::future::Either::Left((Err(_), _)) => break state.complete,
                        futures::future::Either::Right(_) => timer = None,
                    }
                    if let Some((_, policy)) = auto.as_mut() {
                        choice = policy.on_timer(&state);
                    }
                }
                let rows = match choice {
                    Choice::Wait => continue,
                    Choice::List => Vec::new(),
                    Choice::Play(rows) => rows,
                };
                timer = None;
                if let Some((ticket, policy)) = auto.take() {
                    let _ = this.update(cx, |v, cx| {
                        if on_screen(v) {
                            v.finish_auto_choice(ticket, rows, cx);
                        }
                    });
                    // What still arrives is there for when these do not play.
                    chosen = Some((ticket, policy));
                }
            };
            if !complete {
                // `withoutPendingGroups`: a dropped search leaves its other sources without a result.
                let _ = this.update(cx, |v, cx| {
                    if on_screen(v) {
                        if let Some((ticket, _)) = auto {
                            v.finish_auto_choice(ticket, Vec::new(), cx);
                        }
                        let a = v.app();
                        for group in &mut a.stream_groups {
                            group.loading = false;
                        }
                        a.stream_results.replace(a.stream_results.top_row());
                        if a.stream_fetch == streams::status::FetchState::Loading {
                            a.stream_fetch = streams::status::FetchState::Failed;
                        }
                        cx.notify();
                    }
                });
            }
        });
        self.app().stream_search = Some(listener);
    }

    pub(in crate::desktop) fn refresh_visible_streams(&mut self, stamp: &streams::Route, cx: &mut Context<Self>) {
        let a = self.app();
        // Reload may restart a search still in progress, but must not interrupt a different
        // action (opening, download, etc.).
        if !streams::route_matches(a, stamp)
            || a.loading
        {
            return;
        }
        let Page::Streams { meta, video, .. } = &a.page else {
            return;
        };
        let (meta, video) = (meta.clone(), video.clone());
        self.streams(meta, video, cx);
    }

    pub(in crate::desktop) fn play_visible_stream(&mut self, binding: &streams::BoundRow, cx: &mut Context<Self>) {
        let Some((meta, video, row)) = binding.current(self.app(), false) else {
            return;
        };
        let (meta, video, row) = (meta.clone(), video.to_owned(), row.clone());
        self.app().stream_page.replaced = false;
        self.app().stream_page.goes_on = false;
        self.play_row(meta, video, StreamItem::clone(&row), cx);
    }

    pub(in crate::desktop) fn play_row(&mut self, m: Arc<MetaDetails>, vid: String, row: StreamItem, cx: &mut Context<Self>) {
        self.reset_binge_run();
        self.play_row_at(m, vid, row, None, cx)
    }

    pub(in crate::desktop) fn play_row_at(
        &mut self,
        m: Arc<MetaDetails>,
        vid: String,
        row: StreamItem,
        position: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.play_row_at_with_intent(m, vid, row, position, true, cx)
    }

    pub(in crate::desktop) fn play_row_at_with_intent(
        &mut self,
        m: Arc<MetaDetails>,
        vid: String,
        row: StreamItem,
        position: Option<i64>,
        play_when_ready: bool,
        cx: &mut Context<Self>,
    ) {
        self.clear_auto_stream();
        self.play_row_internal(
            m,
            vid,
            row,
            (position, play_when_ready),
            streams::Attempt::default(),
            cx,
        )
    }

    pub(in crate::desktop) fn play_row_internal(
        &mut self,
        m: Arc<MetaDetails>,
        vid: String,
        row: StreamItem,
        start: (Option<i64>, bool),
        attempt: streams::Attempt,
        cx: &mut Context<Self>,
    ) {
        let streams::Attempt { automatic, transcode } = attempt;
        let (position, play_when_ready) = start;
        let asked = self.app().stream_page.asked.take();
        // Another source for what already plays here stays here.
        let may_leave = self.commands.is_none();
        let Some(d) = self.app().data.clone() else { return };
        if !d.can_play(&row) && d.engines.needs_consent(&row) {
            self.ask_p2p(
                streams::Consent {
                    meta: m,
                    video: vid,
                    row,
                    start,
                    automatic,
                    focus: cx.focus_handle(),
                },
                cx,
            );
            return;
        }
        if !d.can_play(&row) {
            self.app().notice = Some(
                if row.needs_local_debrid_resolve() && !d.engines.torrent_enabled() {
                    "Torrent playback is disabled for this profile or the engine is not installed."
                } else {
                    "This source requires an engine not available in this frontend yet."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        // A torrent engine lease owns its account's disk cache. Release it before another
        // torrent takes over, but leave ordinary direct playback running until a handoff.
        if services::network_source(&row).is_none()
            && self.app().active.as_ref().is_some_and(|p| p._torrent.is_some())
        {
            self.end_playback(cx);
        }
        let saved_resume = self.app().home.continue_resume.clone().filter(|resume| {
            position.is_none() && resume.profile == d.profile && resume.parent == m.id && resume.video == vid
                && matches!(&self.app().page, Page::Streams { meta, video, .. } if meta.id == resume.parent && *video == resume.video)
        });
        let ep = m.videos.iter().find(|x| x.id == vid);
        let s = WatchProgressPlaybackSession {
            profile_id: d.profile,
            content_type: m.kind.clone(),
            parent_meta_type: m.kind.clone(),
            parent_meta_id: m.id.clone(),
            title: m.name.clone(),
            video_id: vid.clone(),
            poster: m.poster.clone(),
            logo: m.logo.clone(),
            background: m.background.clone(),
            imdb_id: m.imdb_id.clone(),
            season_number: ep.and_then(|e| e.season),
            episode_number: ep.and_then(|e| e.episode),
            episode_title: ep.map(|e| e.title.clone()),
            provider_name: Some(row.addon_name.clone()),
            provider_addon_id: Some(row.addon_id.clone()),
            ..Default::default()
        };
        let title = m.name.clone();
        let opening = streams::Opening::of(&row, &d);
        let played = row.clone();
        let preparing_from_streams = matches!(&self.app().page, Page::Streams {meta, video, ..}
            if meta.id == m.id && meta.kind == m.kind && *video == vid);
        let writes = self.app().finishing.clone();
        let goes_on = self.app().stream_page.goes_on;
        self.job(
            async move {
                let setup = async move {
                    futures::future::join_all(writes).await;
                    let mut resume = d.resume_with_server(&s, &row).await?;
                    if saved_resume.as_ref().is_some_and(|saved| saved.restart) {
                        resume.position_ms = Some(0);
                        resume.progress_fraction = None;
                    } else if let Some(saved) = saved_resume
                        && (saved.party || resume.position_ms.is_none() && resume.progress_fraction.is_none())
                    {
                        if saved.position > 0 {
                            resume.position_ms = Some(saved.position);
                            resume.progress_fraction = None;
                        } else if let Some(fraction) =
                            saved.fraction.filter(|f| f.is_finite() && *f > 0. && *f <= 1.)
                        {
                            resume.position_ms = None;
                            resume.progress_fraction = Some(fraction);
                        }
                    }
                    let prefs = d.native_playback_settings()?;
                    let prepared = d
                        .prepare_playback(
                            &row,
                            &s.parent_meta_id,
                            &s.video_id,
                            s.season_number,
                            s.episode_number,
                            transcode,
                        )
                        .await?;
                    let start = position.unwrap_or(resume.position_ms.unwrap_or_default());
                    let request = d.outside_request(&row, &prepared, &s).await;
                    let (request, by_itself) = request.unzip();
                    let leaves = match asked {
                        Some(which) => which == services::external_player::Which::Outside,
                        None => by_itself == Some(true),
                    };
                    let outside = match request.clone().filter(|_| may_leave && leaves) {
                        Some(mut request) => {
                            request.resume_position_ms = start;
                            request.force_external = asked.is_some();
                            Some(d.go_outside(request).await)
                        }
                        None => None,
                    };
                    if outside.is_none() && !goes_on {
                        let percent = f64::from(resume.progress_fraction.unwrap_or_default()) * 100.;
                        d.tracking().prepare_playback(&s, percent).await;
                    }
                    let tracking = outside.is_none().then(|| d.watch_playback(&s));
                    let presence_allowed = discord::allowed(&d).unwrap_or(false);
                    Ok::<_, String>((
                        d,
                        s,
                        resume,
                        prefs,
                        prepared,
                        (outside, tracking, request),
                        presence_allowed,
                    ))
                }
                .await;
                Ok(setup)
            },
            cx,
            move |v, setup, cx| {
                let (d, s, resume, prefs, prepared, (outside, tracking, elsewhere), presence_allowed) =
                    match setup {
                        Ok(value) => value,
                        Err(error) if automatic => {
                            v.attempt_auto_stream(Some(error), cx);
                            return;
                        }
                        Err(error) => {
                            v.app().notice = Some(crate::locale_format::message(cx, &error));
                            return;
                        }
                    };
                let own_link = prepared.file.is_none()
                    && prepared.torrent.is_none()
                    && prepared.usenet.is_none()
                    && prepared.server.is_none();
                let opened = own_link.then(|| failed_source::Opened {
                    url: prepared.url.clone(),
                    kept: automatic && v.opens_kept_link(),
                });
                // The host's own stream is not this profile's to come back to.
                let shared = v.app().party.is_shared(&played);
                if let Some(link) = prepared.link.clone().filter(|_| !shared) {
                    d.keep_link(&m, &vid, link);
                }
                if let Some(opened) = outside {
                    v.opened_outside(opened, prepared.usenet, cx);
                    return;
                }
                let auto_stream = if automatic {
                    let Some(run) = v.app().auto_stream.take() else {
                        return;
                    };
                    Some(run)
                } else {
                    None
                };
                let navigation = playback_navigation::Preferences::from(&prefs);
                let resize_mode = prefs.resize_mode;
                let interface = prefs.interface;
                let start = position.unwrap_or(resume.position_ms.unwrap_or_default());
                let fraction = resume.progress_fraction.filter(|_| position.is_none());
                let mut config = nuvio_core::PlayerInitConfig {
                    source_url: prepared.url,
                    play_when_ready,
                    header_lines: prepared.headers,
                    initial_position_ms: start,
                    initial_progress_fraction: fraction,
                    ..prepared.file.unwrap_or_default()
                };
                prefs.configure(&mut config);
                let keys = played.behavior_hints.clear_keys.as_deref();
                if let Some(keys) = keys.filter(|keys| !keys.trim().is_empty()) {
                    config.lavf_options = Some(nuvio_player::mpv_session::clear_key_lavf_options(keys));
                }
                let subtitles = if let Some(server) = &prepared.server {
                    let mut subtitled = played.clone();
                    subtitled.external_subtitles = server.lease.subtitles().to_vec();
                    d.play_subtitles(&config, Some((&s, &subtitled)))
                } else {
                    d.play_subtitles(&config, Some((&s, &played)))
                };
                let url = played.url.clone().unwrap_or_default();
                let party = crate::desktop::party::title(&s, Some(&played), &url, &config.header_lines);
                v.open_config_with_tracks(
                    config,
                    title,
                    crate::player::TrackPreferences::from_profile(prefs)
                        .with_subtitles(subtitles)
                        .with_video_delay(d.db.clone(), d.profile, &s.video_id),
                    resize_mode,
                    cx,
                );
                d.keep_binge_group(&m.id, &played);
                let a = v.app();
                a.stream_page.replaced |= auto_stream.as_ref().is_some_and(|run| run.replaces);
                a.stream_page.playing = Some(played);
                a.stream_page.opened = opened;
                a.auto_stream = auto_stream;
                if automatic && v.commands.is_none() {
                    v.attempt_auto_stream(None, cx);
                    return;
                }
                v.interface = interface;
                v.app().playback_navigation.preferences = navigation;
                if v.commands.is_some() {
                    v.find_segments(&s, start, fraction, cx);
                    v.find_warnings(&s, cx);
                    v.pick_shuffled_next(cx);
                    if !automatic {
                        v.app().home.continue_resume = None;
                    }
                    v.set_party_title(party, cx);
                    v.app().presence.begin(presence_allowed, &s);
                    let (tx, mut rx) = tokio::sync::watch::channel(None);
                    let marker = services::resume_launch::Marker::from_session(&s);
                    let normal_exit = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let writer_exit = normal_exit.clone();
                    // open_config_internal stopped the previous player. The newly added
                    // writer barrier must also settle before this session can mark its identity.
                    let previous_writers = v.app().finishing.clone();
                    let writer = rt().spawn(async move {
                        futures::future::join_all(previous_writers).await;
                        let mut marked = !writer_exit.load(std::sync::atomic::Ordering::Acquire)
                            && marker.as_ref().is_some_and(|m| d.mark_interrupted_playback(m).unwrap_or(false));
                        while rx.changed().await.is_ok() {
                            let sample = rx.borrow_and_update().clone();
                            if let Some(p) = sample {
                                if d.record(&s, &p).is_err() {
                                    eprintln!("Nuvio could not save playback progress.");
                                } else {
                                    // Before this first ordinary progress write there may be no owned
                                    // identity to mark. Never retain a raw launch/engine source value.
                                    if !marked && !writer_exit.load(std::sync::atomic::Ordering::Acquire) {
                                        marked = marker
                                            .as_ref()
                                            .is_some_and(|m| d.mark_interrupted_playback(m).unwrap_or(false));
                                    }
                                }
                            }
                        }
                        if marked && writer_exit.load(std::sync::atomic::Ordering::Acquire)
                            && let Some(marker) = marker.as_ref()
                        {
                            let _ = d.clear_interrupted_playback(marker);
                        }
                    });
                    v.app().resume_normal_exit = Some(normal_exit);
                    v.app().active = Some(ActivePlayback {
                        _torrent: prepared.torrent,
                        usenet: prepared.usenet,
                        usenet_started: false,
                        elsewhere,
                        server: prepared.server,
                        writer,
                        sink: tx,
                        tracking,
                        last: Instant::now(),
                        paused: false,
                    });
                }
            },
        );
        self.app().stream_opening = opening.filter(|_| preparing_from_streams);
    }

    // Closing the app with its player still open intentionally retains the marker.
    // Normal Back/stop/handoff, unlike app quit, marks the writer to compare-and-clear.
    pub(crate) fn normal_player_departure(&mut self) {
        if let Some(flag) = self.desktop.as_mut().and_then(|a| a.resume_normal_exit.take()) {
            flag.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub(crate) fn record_snapshot(&mut self, closing: bool) {
        let playing = self.desktop.as_ref().is_some_and(|a| a.active.is_some());
        let look = playing.then(|| services::tracking::Look {
            content_end: self.content_end_percent(),
            hidden: self.minimised && self.pip.is_none(),
            playback: (*self.output.playback).clone(),
        });
        let shown = self.output.picture().is_some();
        let p = &self.output.playback;
        if let Some(a) = self.desktop.as_mut() {
            a.presence.observe(p, shown, closing);
        }

        let unverified_auto = !shown && self.desktop.as_ref().is_some_and(|app| app.auto_stream.is_some());
        if let Some(active) = self.desktop.as_mut().and_then(|a| a.active.as_mut())
            && let Some(look) = look
        {
            if shown
                && !active.usenet_started
                && let Some(lease) = &active.usenet
            {
                lease.first_frame();
                active.usenet_started = true;
            }
            if let Some(server) = &mut active.server {
                server.observe(p, shown, self.output.error.is_some());
            }
            if let Some(tracking) = &active.tracking {
                tracking.observe(&look, shown, closing);
            }
            if !unverified_auto
                && (closing
                    || active.last.elapsed() >= Duration::from_secs(60)
                    || active.paused != p.paused
                    || p.ended)
            {
                active.sink.send_replace(Some(look));
                active.last = Instant::now();
                active.paused = p.paused
            }
        }
        if closing && let Some(a) = self.desktop.as_mut() {
            a.resume_normal_exit = None;
            if let Some(active) = a.active.take() {
                a.let_go(active);
            }
        }
    }
}

impl Desktop {
    /// The next playback waits for what this one still writes.
    pub(in crate::desktop) fn let_go(&mut self, active: ActivePlayback) {
        self.finishing.retain(|job| job.clone().now_or_never().is_none());
        drop(active.sink);
        if let Some(tracking) = active.tracking {
            account_sync::before_exit(tracking.finish().map(|_| ()));
        }
        if let Some(server) = active.server {
            let done = server.finish().map(|_| ()).boxed().shared();
            account_sync::before_exit(done.clone());
            self.finishing.push(done);
        }
        self.finishing.push(active.writer.map(|_| ()).boxed().shared());
    }
}
