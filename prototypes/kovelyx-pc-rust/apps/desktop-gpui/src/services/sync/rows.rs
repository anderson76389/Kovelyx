//! What the account keeps row by row: the library, the progress and the watched history. The
//! stored state marks the rows that still have to be sent, so those survive a restart.
use super::{Gone, Halt, Link, Removals, Step, comes};
use nuvio_core::{library::is_server_item_id, watched::WatchedDeleteKey};
use nuvio_trackers::{
    WatchProgressEntry, WatchProgressState, WatchedState,
    state::{DELTA_PAGE_SIZE, entry_to_record},
    tracking::{LibrarySourceMode, WatchProgressSource},
    watched::{WATCHED_DELTA_PAGE_SIZE, WATCHED_PAGE_SIZE, WatchedItem, watched_item_key},
};
use std::collections::BTreeMap;

/// `LibraryRepository`: the database knows what is pending and where the last read ended.
#[derive(Default)]
pub(super) struct Library {
    pub ready: bool,
    pub changed: bool,
}
impl Library {
    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready { Ok(()) } else { self.sync(link).await }
    }
    pub async fn sync(&mut self, link: &Link) -> Step {
        // A library that a service keeps is read there (`pull_library`).
        if link.data.tracking().library_source() != LibrarySourceMode::Local {
            self.ready = true;
            return self.send(link).await;
        }
        let work = link
            .accounts
            .sync_library_for(&link.data.db, link.data.profile, &link.user);
        self.changed |= link.ask(work).await?;
        self.ready = true;
        Ok(())
    }
    pub async fn send(&mut self, link: &Link) -> Step {
        let (db, profile) = (&link.data.db, link.data.profile);
        if db.library_pending(profile)?.is_empty() {
            return Ok(());
        }
        link.ask(link.accounts.push_library(db, profile)).await
    }
}

/// Whether the profile keeps its progress and watched history in the account, and not in a
/// tracking service.
fn kept_in_account(link: &Link) -> Step<bool> {
    Ok(link.data.watch_progress_source()? == WatchProgressSource::NuvioSync)
}

/// Whether the account's own progress and history are here as a whole.
pub(super) fn history_read(link: &Link, progress: &Progress, watched: &Watched) -> Step<bool> {
    Ok(progress.ready
        && watched.ready
        && kept_in_account(link)?
        && link.data.progress()?.delta_initialized
        && stored_marks(link)?.delta_initialized)
}

/// Where the removals that still have to be sent are kept.
const REMOVED_PROGRESS: &str = "gpui_removed_progress";
const REMOVED_MARKS: &str = "gpui_removed_marks";

/// `WatchProgressRepository`.
pub(super) struct Progress {
    pub ready: bool,
    pub changed: bool,
    /// Something could not be sent: the account may have newer rows by now.
    behind: bool,
    rows: Removals<()>,
}

fn progress_keys(state: &WatchProgressState) -> BTreeMap<String, ()> {
    state
        .entries()
        .iter()
        .filter(|entry| !is_server_item_id(Some(&entry.parent_meta_id)))
        .map(|entry| (entry.resolved_progress_key(), ()))
        .collect()
}

impl Progress {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            behind: false,
            rows: Removals::open(link, REMOVED_PROGRESS, progress_keys(&link.data.progress()?))?,
        })
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready {
            return Ok(());
        }
        if kept_in_account(link)? {
            self.snapshot(link).await?;
        }
        self.ready = true;
        // What was watched while nothing could be sent, and is newer than the account's row.
        self.send(link).await
    }

    pub async fn sync(&mut self, link: &Link) -> Step {
        if !self.ready {
            return self.first(link).await;
        }
        if kept_in_account(link)? {
            self.changes(link).await?;
        }
        self.send(link).await
    }

    /// What changed in the account since the last read. Before anything that waited here is sent.
    async fn changes(&mut self, link: &Link) -> Step {
        loop {
            let state = link.data.progress()?;
            if !state.delta_initialized {
                return self.snapshot(link).await;
            }
            let cursor = state.delta_cursor_event_id;
            let events = link
                .ask(
                    link.accounts
                        .pull_watch_progress_delta(link.data.profile, cursor, DELTA_PAGE_SIZE),
                )
                .await;
            let events = match events {
                Ok(events) => events,
                Err(Halt::Gone) => return Err(Halt::Gone),
                Err(Halt::Failed(_)) => return self.snapshot(link).await,
            };
            let full = events.len() >= DELTA_PAGE_SIZE;
            self.changed |= self.store(link, |state, gone| {
                let last = events.iter().map(|event| event.event_id).max().unwrap_or(cursor);
                let kept: Vec<_> = events
                    .iter()
                    .filter(|event| comes(gone, &event.resolved_progress_key(), event.last_watched))
                    .cloned()
                    .collect();
                let changed = state.apply_delta(&kept).changed;
                state.delta_cursor_event_id = state.delta_cursor_event_id.max(last);
                changed
            })?;
            if !full {
                return Ok(());
            }
        }
    }

    /// `pullFullFromAdapter`: the whole list, with the cursor read before it.
    pub(super) async fn snapshot(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let (cursor, records) = link
            .ask(async {
                let cursor = link.accounts.watch_progress_delta_cursor(profile).await?;
                Ok((cursor, link.accounts.pull_watch_progress(profile).await?))
            })
            .await?;
        self.changed |= self.store(link, |state, gone| {
            let kept: Vec<_> = records
                .iter()
                .filter(|record| comes(gone, &record.resolved_progress_key(), record.last_watched))
                .cloned()
                .collect();
            let changed = state.apply_snapshot(&kept, false);
            state.delta_cursor_event_id = cursor;
            state.delta_initialized = true;
            changed
        })?;
        Ok(())
    }

    /// Changes the stored rows, told which ones were removed here and must not come back.
    fn store(
        &mut self,
        link: &Link,
        mut change: impl FnMut(&mut WatchProgressState, &mut BTreeMap<String, Gone<()>>) -> bool,
    ) -> Step<bool> {
        let known = &self.rows;
        let (rows, changed) = link.data.db.update_watch_progress(link.data.profile, |raw| {
            let mut state = WatchProgressState::decode(raw);
            let before = state.encode();
            // This runs again when the rows changed meanwhile, so it starts from a copy.
            let mut rows = known.clone();
            rows.look(progress_keys(&state));
            let changed = change(&mut state, &mut rows.gone);
            rows.known = progress_keys(&state);
            let after = state.encode();
            ((after != before).then_some(after), (rows, changed))
        })?;
        self.rows = rows;
        Ok(changed)
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready {
            return Ok(());
        }
        let state = link.data.progress()?;
        let kept = kept_in_account(link)?;
        if kept && !state.delta_initialized {
            // The stored rows were lost or replaced, not removed one by one: nothing here may
            // delete the account's. They are read again instead.
            self.rows = Removals::new(progress_keys(&state));
            self.snapshot(link).await?;
        } else if kept {
            self.rows.look(progress_keys(&state));
        } else {
            // A service keeps the progress now. What was removed before that still has to go.
            self.rows.replace(progress_keys(&state));
        }
        self.rows.save(link, REMOVED_PROGRESS)?;
        if std::mem::replace(&mut self.behind, true) && kept {
            self.changes(link).await?;
        }
        let state = link.data.progress()?;
        let unsent: Vec<WatchProgressEntry> = state
            .dirty_keys()
            .iter()
            .filter_map(|key| state.entry(key))
            .filter(|entry| !is_server_item_id(Some(&entry.parent_meta_id)))
            .cloned()
            .collect();
        for batch in unsent.chunks(DELTA_PAGE_SIZE) {
            let records: Vec<_> = batch.iter().map(entry_to_record).collect();
            link.ask(link.accounts.push_watch_progress(link.data.profile, &records))
                .await?;
            link.data.db.update_watch_progress(link.data.profile, |raw| {
                let mut state = WatchProgressState::decode(raw);
                let changed = state.acknowledge_push(batch);
                (changed.then(|| state.encode()), ())
            })?;
        }
        let gone: Vec<String> = self.rows.gone.keys().cloned().collect();
        if !gone.is_empty() {
            link.ask(link.accounts.delete_watch_progress(link.data.profile, &gone))
                .await?;
            self.rows.gone.retain(|key, _| !gone.contains(key));
            self.rows.save(link, REMOVED_PROGRESS)?;
        }
        self.behind = false;
        Ok(())
    }
}

/// `WatchedRepository`, for the marks kept in the account.
pub(super) struct Watched {
    pub ready: bool,
    pub changed: bool,
    behind: bool,
    rows: Removals<WatchedDeleteKey>,
}

fn watched_keys(state: &WatchedState) -> BTreeMap<String, WatchedDeleteKey> {
    state
        .items()
        .iter()
        .filter(|item| !is_server_item_id(Some(&item.id)))
        .map(|item| (item.key(), item.to_delete_key()))
        .collect()
}

fn stored_marks(link: &Link) -> Step<WatchedState> {
    let raw = link.data.db.watched_payload(link.data.profile)?;
    Ok(WatchedState::decode(raw.as_deref()))
}

impl Watched {
    pub fn open(link: &Link) -> Step<Self> {
        Ok(Self {
            ready: false,
            changed: false,
            behind: false,
            rows: Removals::open(link, REMOVED_MARKS, watched_keys(&stored_marks(link)?))?,
        })
    }

    pub async fn first(&mut self, link: &Link) -> Step {
        if self.ready {
            return Ok(());
        }
        if kept_in_account(link)? {
            self.snapshot(link).await?;
        }
        self.ready = true;
        self.send(link).await
    }

    pub async fn sync(&mut self, link: &Link) -> Step {
        if !self.ready {
            return self.first(link).await;
        }
        if kept_in_account(link)? {
            self.changes(link).await?;
        }
        self.send(link).await
    }

    /// What changed in the account since the last read. Before anything that waited here is sent.
    async fn changes(&mut self, link: &Link) -> Step {
        loop {
            let state = stored_marks(link)?;
            if !state.delta_initialized {
                return self.snapshot(link).await;
            }
            let cursor = state.delta_cursor_event_id;
            let events = link
                .ask(
                    link.accounts
                        .pull_watched_delta(link.data.profile, cursor, WATCHED_DELTA_PAGE_SIZE),
                )
                .await?;
            let full = events.len() >= WATCHED_DELTA_PAGE_SIZE;
            self.changed |= self.store(link, |state, gone| {
                let last = events.iter().map(|event| event.event_id).max().unwrap_or(cursor);
                let kept: Vec<_> = events
                    .iter()
                    .filter(|event| {
                        let key = watched_item_key(
                            &event.content_type,
                            &event.content_id,
                            event.season,
                            event.episode,
                        );
                        comes(gone, &key, event.watched_at)
                    })
                    .cloned()
                    .collect();
                let changed = state.apply_delta(&kept);
                state.delta_cursor_event_id = state.delta_cursor_event_id.max(last);
                changed
            })?;
            if !full {
                return Ok(());
            }
        }
    }

    /// The watched marks on posters.
    pub fn show(&self, link: &Link) {
        if let Ok(state) = stored_marks(link) {
            link.data.show_watched_posters(&state);
        }
    }

    pub(super) async fn snapshot(&mut self, link: &Link) -> Step {
        let profile = link.data.profile;
        let (cursor, records) = link
            .ask(async {
                let cursor = link.accounts.watched_delta_cursor(profile).await?;
                Ok((
                    cursor,
                    link.accounts.pull_watched(profile, WATCHED_PAGE_SIZE).await?,
                ))
            })
            .await?;
        self.changed |= self.store(link, |state, gone| {
            let kept: Vec<_> = records
                .iter()
                .filter(|record| {
                    let key = watched_item_key(
                        &record.content_type,
                        &record.content_id,
                        record.season,
                        record.episode,
                    );
                    comes(gone, &key, record.watched_at)
                })
                .cloned()
                .collect();
            let changed = state.apply_snapshot(&kept, false);
            state.delta_cursor_event_id = cursor;
            state.delta_initialized = true;
            changed
        })?;
        Ok(())
    }

    fn store(
        &mut self,
        link: &Link,
        mut change: impl FnMut(&mut WatchedState, &mut BTreeMap<String, Gone<WatchedDeleteKey>>) -> bool,
    ) -> Step<bool> {
        let known = &self.rows;
        let (rows, changed) = link.data.db.update_watched(link.data.profile, |raw| {
            let mut state = WatchedState::decode(raw);
            let before = state.encode();
            // This runs again when the rows changed meanwhile, so it starts from a copy.
            let mut rows = known.clone();
            rows.look(watched_keys(&state));
            let changed = change(&mut state, &mut rows.gone);
            rows.known = watched_keys(&state);
            let after = state.encode();
            ((after != before).then_some(after), (rows, changed))
        })?;
        self.rows = rows;
        Ok(changed)
    }

    pub async fn send(&mut self, link: &Link) -> Step {
        if !self.ready {
            return Ok(());
        }
        let state = stored_marks(link)?;
        if !kept_in_account(link)? {
            self.rows.replace(watched_keys(&state));
            return self.send_removals(link).await;
        }
        if !state.delta_initialized {
            // As for the progress: lost rows are read again, never deleted from the account.
            self.rows = Removals::new(watched_keys(&state));
            self.snapshot(link).await?;
        } else {
            self.rows.look(watched_keys(&state));
        }
        self.rows.save(link, REMOVED_MARKS)?;
        if std::mem::replace(&mut self.behind, true) {
            self.changes(link).await?;
        }
        let state = stored_marks(link)?;
        let unsent: Vec<WatchedItem> = state
            .items()
            .into_iter()
            .filter(|item| state.dirty_keys().contains(&item.key()) && !is_server_item_id(Some(&item.id)))
            .collect();
        for batch in unsent.chunks(WATCHED_PAGE_SIZE) {
            let records: Vec<_> = batch.iter().map(WatchedItem::to_sync_record).collect();
            link.ask(link.accounts.push_watched(link.data.profile, &records))
                .await?;
            link.data.db.update_watched(link.data.profile, |raw| {
                let mut state = WatchedState::decode(raw);
                let changed = state.acknowledge_push(batch);
                (changed.then(|| state.encode()), ())
            })?;
        }
        self.send_removals(link).await?;
        self.behind = false;
        Ok(())
    }

    async fn send_removals(&mut self, link: &Link) -> Step {
        let gone: Vec<(String, WatchedDeleteKey)> = self
            .rows
            .gone
            .iter()
            .map(|(key, gone)| (key.clone(), gone.row.clone()))
            .collect();
        if !gone.is_empty() {
            let keys: Vec<_> = gone.iter().map(|(_, row)| row.clone()).collect();
            link.ask(link.accounts.delete_watched(link.data.profile, &keys))
                .await?;
            for (key, _) in gone {
                self.rows.gone.remove(&key);
            }
            self.rows.save(link, REMOVED_MARKS)?;
        }
        Ok(())
    }
}
