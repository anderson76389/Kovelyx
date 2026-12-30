//! Keeps the open profile and its account in step without a button: everything is read once when
//! the profile opens, activity again every 15 minutes and when the window returns, and what
//! changes here is sent shortly after. Upstream does this in `SyncManager` and in the push
//! observers of each repository.
//!
//! Every part compares the stored data with what it was at the last exchange, so no screen has to
//! announce its writes. Nothing is sent before that part has been read from the account once, and
//! a document the account replaces as a whole (settings, keys, Home layout, collections) is read
//! again before each send, so only what was changed here goes over it.
//!
//! The dates of the calendar are exchanged by the release's own `calendar.rs`, which only gets the
//! account while this runs.
mod addons;
mod documents;
mod plugins;
mod rows;
mod servers;
mod settings;

use super::Data;
use nuvio_storage::{StorageError, profile_setting_key};
use nuvio_sync::{Accounts, AuthError, User};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};

/// How long one exchange, which may take several requests, can last.
const EXCHANGE_LIMIT: Duration = Duration::from_secs(60);
/// Wait after a failed exchange. It doubles up to the second value.
const RETRY: (Duration, Duration) = (Duration::from_secs(15), Duration::from_secs(15 * 60));

/// The times upstream uses; tests shorten them.
#[derive(Clone, Copy)]
struct Pace {
    /// Local changes are looked for this often and sent once a turn passes without a new one.
    tick: Duration,
    /// `FOREGROUND_DELAY` and `ACTIVITY_MIN_INTERVAL`.
    foreground: (Duration, Duration),
    /// `PERIODIC_INTERVAL`.
    periodic: Duration,
}
const PACE: Pace = Pace {
    tick: Duration::from_millis(500),
    foreground: (Duration::from_millis(2500), Duration::from_secs(2 * 60)),
    periodic: Duration::from_secs(15 * 60),
};
/// Kept with the settings of a profile while it is in step. When it is missing, the profile's data
/// was deleted, and that must not look like the user removing everything one by one.
const OPEN: &str = "gpui_account_sync";
/// Turns a change can wait for a quiet one.
const MAX_WAIT: u8 = 6;

/// What an exchange changed in this profile, for the screens to read again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pulled {
    pub settings: bool,
    pub library: bool,
    pub progress: bool,
    pub watched: bool,
    pub home: bool,
    pub collections: bool,
    pub servers: bool,
    pub addons: bool,
}
impl Pulled {
    pub(crate) fn and(self, more: Self) -> Self {
        Self {
            settings: self.settings | more.settings,
            library: self.library | more.library,
            progress: self.progress | more.progress,
            watched: self.watched | more.watched,
            home: self.home | more.home,
            collections: self.collections | more.collections,
            servers: self.servers | more.servers,
            addons: self.addons | more.addons,
        }
    }
}

/// Why an exchange stopped.
#[derive(Debug, PartialEq, Eq)]
enum Halt {
    /// The account signed out, another one signed in, or the profile was deleted.
    Gone,
    Failed(&'static str),
}
type Step<T = ()> = std::result::Result<T, Halt>;

impl From<StorageError> for Halt {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::SessionClosed => Self::Gone,
            _ => Self::Failed("the local data could not be read or written"),
        }
    }
}
impl From<String> for Halt {
    fn from(_: String) -> Self {
        Self::Failed("the local data could not be read or written")
    }
}

/// One profile of the account that opened it.
struct Link {
    accounts: Arc<Accounts>,
    user: User,
    data: Data,
}
impl Link {
    async fn ask<T>(&self, work: impl Future<Output = std::result::Result<T, AuthError>>) -> Step<T> {
        let bound = self.accounts.as_user(&self.user, work);
        match tokio::time::timeout(EXCHANGE_LIMIT, bound).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(AuthError::Expired)) if !self.signed_in().await => Err(Halt::Gone),
            Ok(Err(AuthError::Expired)) => Err(Halt::Failed("the session has expired")),
            Ok(Err(AuthError::InvalidResponse)) => Err(Halt::Failed("the answer could not be read")),
            Ok(Err(AuthError::Storage)) => Err(Halt::Failed("the local data could not be written")),
            Ok(Err(_)) => Err(Halt::Failed("the request failed")),
            Err(_) => Err(Halt::Failed("the request took too long")),
        }
    }
    async fn signed_in(&self) -> bool {
        self.accounts.current_user().await.as_ref() == Some(&self.user)
    }
}

/// The rows of a list at the last look, and those removed here that the account still has.
#[derive(Clone)]
struct Removals<K> {
    known: BTreeMap<String, K>,
    gone: BTreeMap<String, Gone<K>>,
}
/// A row removed here, and when.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Gone<K> {
    row: K,
    at: i64,
}
impl<K: Clone + serde::Serialize + serde::de::DeserializeOwned> Removals<K> {
    fn new(known: BTreeMap<String, K>) -> Self {
        Self {
            known,
            gone: BTreeMap::new(),
        }
    }
    /// With what was removed the last time the app ran and could not be sent.
    fn open(link: &Link, name: &str, known: BTreeMap<String, K>) -> Step<Self> {
        let raw = link
            .data
            .db
            .get_setting(&profile_setting_key(name, link.data.profile))?;
        let mut rows = Self::new(known);
        rows.gone = raw
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        rows.gone.retain(|key, _| !rows.known.contains_key(key));
        Ok(rows)
    }
    /// Keeps the removals for the next start.
    fn save(&self, link: &Link, name: &str) -> Step {
        let key = profile_setting_key(name, link.data.profile);
        let saved = link.data.db.get_setting(&key)?;
        let now = (!self.gone.is_empty())
            .then(|| serde_json::to_string(&self.gone))
            .transpose()
            .map_err(|_| Halt::Failed("the local data could not be written"))?;
        if saved == now {
            return Ok(());
        }
        match now {
            Some(now) => link.data.db.set_setting(&key, &now)?,
            None => link.data.db.remove_setting(&key)?,
        }
        Ok(())
    }
    /// What is not there any more was removed here.
    fn look(&mut self, now: BTreeMap<String, K>) {
        let at = super::now();
        let before = std::mem::replace(&mut self.known, now);
        self.gone.extend(
            before
                .into_iter()
                .filter(|(key, _)| !self.known.contains_key(key))
                .map(|(key, row)| (key, Gone { row, at })),
        );
        self.gone.retain(|key, _| !self.known.contains_key(key));
    }
    /// The rows changed for another reason than that somebody removed them.
    fn replace(&mut self, now: BTreeMap<String, K>) {
        self.known = now;
        self.gone.retain(|key, _| !self.known.contains_key(key));
    }
}

/// Whether a row of the account may come here: not when it was removed here, unless it is from later.
fn comes<K>(gone: &mut BTreeMap<String, Gone<K>>, key: &str, at: i64) -> bool {
    match gone.get(key) {
        Some(removed) if at > removed.at => gone.remove(key).is_some(),
        Some(_) => false,
        None => true,
    }
}

/// When something that failed may be tried again.
struct Retry {
    at: Instant,
    wait: Duration,
}
impl Retry {
    fn new() -> Self {
        Self {
            at: Instant::now(),
            wait: RETRY.0,
        }
    }
    fn due(&self) -> bool {
        Instant::now() >= self.at
    }
    fn after(&mut self, result: &Step) {
        if result.is_ok() {
            self.wait = RETRY.0;
        } else {
            self.at = Instant::now() + self.wait;
            self.wait = (self.wait * 2).min(RETRY.1);
        }
    }
    /// No later than `delay` from now, and as patient as at first.
    fn hurry(&mut self, delay: Duration) {
        self.at = self.at.min(Instant::now() + delay);
        self.wait = RETRY.0;
    }
}

struct Session {
    link: Link,
    settings: settings::Settings,
    credentials: settings::Credentials,
    addons: addons::Addons,
    library: rows::Library,
    progress: rows::Progress,
    watched: rows::Watched,
    home: documents::Home,
    collections: documents::Collections,
    plugins: plugins::Plugins,
    servers: servers::Servers,
    /// Whether the rows read at the start were handed on.
    named: bool,
    events: mpsc::UnboundedSender<Pulled>,
    pace: Pace,
    /// `Database::change_count` at the last look, and how many turns a change has waited.
    seen: u64,
    waited: u8,
    reads: Retry,
    sends: Retry,
    activity_at: Instant,
    activity_done: Option<Instant>,
}

impl Session {
    /// Remembers what this profile looks like before the account is read, so that a change made
    /// meanwhile is still known to be one.
    fn open(link: Link, events: mpsc::UnboundedSender<Pulled>, pace: Pace) -> Step<Self> {
        let data = &link.data;
        data.db
            .set_setting(&profile_setting_key(OPEN, data.profile), "true")?;
        Ok(Self {
            settings: settings::Settings::open(&link)?,
            credentials: settings::Credentials::open(&link)?,
            addons: addons::Addons::open(&link)?,
            library: Default::default(),
            progress: rows::Progress::open(&link)?,
            watched: rows::Watched::open(&link)?,
            home: documents::Home::open(&link)?,
            collections: documents::Collections::open(&link)?,
            plugins: plugins::Plugins::open(&link)?,
            servers: Default::default(),
            named: false,
            seen: link.data.db.change_count()?,
            waited: 0,
            reads: Retry::new(),
            sends: Retry::new(),
            activity_at: Instant::now() + pace.periodic,
            activity_done: None,
            link,
            events,
            pace,
        })
    }

    fn ready(&self) -> bool {
        self.settings.ready
            && self.credentials.ready
            && self.addons.ready
            && self.library.ready
            && self.progress.ready
            && self.watched.ready
            && self.home.ready
            && self.collections.ready
            && self.plugins.ready
            && self.servers.ready
    }

    fn still_open(&self) -> Step {
        let mark = profile_setting_key(OPEN, self.link.data.profile);
        match self.link.data.db.get_setting(&mark)? {
            Some(_) => Ok(()),
            None => Err(Halt::Gone),
        }
    }

    /// Whatever is due now. It can be dropped at any await: what it had left is done next time.
    async fn turn(&mut self) -> Step {
        self.report();
        if self.ready() || !self.reads.due() {
            tokio::time::sleep(self.pace.tick).await;
        }
        let activity = Instant::now() >= self.activity_at;
        let result = if self.reads.due() && (activity || !self.ready()) {
            let mut result = Ok(());
            if !self.ready() {
                result = self.pull().await;
            }
            if activity && result != Err(Halt::Gone) {
                result = result.and(self.activity().await);
            }
            self.reads.after(&result);
            result
        } else if self.sends.due() {
            let result = self.local_changes().await;
            self.sends.after(&result);
            result
        } else {
            Ok(())
        };
        self.report();
        match result {
            Err(Halt::Gone) => Err(Halt::Gone),
            _ => Ok(()),
        }
    }

    /// The first exchange, or the parts of it that failed. `runOrderedProfileSync`: the settings
    /// first, because they say where progress is kept, then the rest together.
    async fn pull(&mut self) -> Step {
        self.still_open()?;
        let mut result = Ok(());
        if !self.settings.ready {
            let sources = self.link.data.tracking().settings();
            result = note(result, "settings", self.settings.sync(&self.link).await)?;
            self.link.data.tracking().settings_changed(&sources);
        }
        if !self.credentials.ready {
            result = note(result, "keys", self.credentials.sync(&self.link).await)?;
        }
        // Before the Home layout, which is about their catalogs.
        result = note(result, "addons", self.addons.first(&self.link).await)?;
        self.report();
        let link = &self.link;
        let (library, progress, watched, home, collections, plugins, servers) = tokio::join!(
            async {
                let library = self.library.first(link).await;
                // Also when it could not be read: nothing waits for it from here on.
                link.data.tracking().library_read();
                library
            },
            self.progress.first(link),
            self.watched.first(link),
            self.home.first(link),
            self.collections.first(link),
            self.plugins.first(link),
            self.servers.first(link),
        );
        result = note(result, "library", library)?;
        result = note(result, "progress", progress)?;
        result = note(result, "watched history", watched)?;
        result = note(result, "Home layout", home)?;
        result = note(result, "collections", collections)?;
        result = note(result, "plugins", plugins)?;
        result = note(result, "media servers", servers)?;
        if result.is_ok() {
            self.rested();
        }
        result
    }

    /// `runActivityProfileSync`: the library, the progress and the watched history.
    async fn activity(&mut self) -> Step {
        self.still_open()?;
        let link = &self.link;
        let (library, progress, watched, ()) = tokio::join!(
            self.library.sync(link),
            self.progress.sync(link),
            self.watched.sync(link),
            link.data.tracking().refresh_sources(),
        );
        let mut result = note(Ok(()), "library", library)?;
        result = note(result, "progress", progress)?;
        result = note(result, "watched history", watched)?;
        if result.is_ok() {
            self.rested();
        }
        result
    }

    fn rested(&mut self) {
        let now = Instant::now();
        self.activity_done = Some(now);
        self.activity_at = now + self.pace.periodic;
    }

    /// `requestForegroundPull`: soon after the window returns, unless activity was just read.
    fn foreground(&mut self) {
        let (delay, interval) = self.pace.foreground;
        self.reads.hurry(delay);
        self.sends.hurry(delay);
        if self.activity_done.is_none_or(|done| done.elapsed() >= interval) {
            self.activity_at = self.activity_at.min(Instant::now() + delay);
        }
    }

    async fn local_changes(&mut self) -> Step {
        let count = self.link.data.db.change_count()?;
        let moved = count != self.seen;
        self.seen = count;
        if moved {
            self.waited += 1;
            if self.waited < MAX_WAIT {
                return Ok(());
            }
        }
        if self.waited == 0 {
            return Ok(());
        }
        self.link.data.tracking().addons_changed();
        self.send().await?;
        self.waited = 0;
        Ok(())
    }

    /// Sends what changed here, in every part that has been read from the account.
    async fn send(&mut self) -> Step {
        self.still_open()?;
        let link = &self.link;
        let mut result = note(Ok(()), "settings", self.settings.send(link).await)?;
        result = note(result, "keys", self.credentials.send(link).await)?;
        result = note(result, "addons", self.addons.send(link).await)?;
        result = note(result, "library", self.library.send(link).await)?;
        result = note(result, "progress", self.progress.send(link).await)?;
        result = note(result, "watched history", self.watched.send(link).await)?;
        result = note(result, "Home layout", self.home.send(link).await)?;
        result = note(result, "collections", self.collections.send(link).await)?;
        result = note(result, "plugins", self.plugins.send(link).await)?;
        note(result, "media servers", self.servers.send(link).await)?
    }

    /// Tells the screens what the exchanges changed since the last report.
    fn report(&mut self) {
        let take = |flag: &mut bool| std::mem::take(flag);
        let pulled = Pulled {
            settings: take(&mut self.settings.changed) | take(&mut self.credentials.changed),
            library: take(&mut self.library.changed),
            progress: take(&mut self.progress.changed),
            watched: take(&mut self.watched.changed),
            home: take(&mut self.home.changed),
            collections: take(&mut self.collections.changed),
            servers: take(&mut self.servers.changed),
            addons: take(&mut self.addons.changed),
        };
        if pulled.library {
            // The saved marks on posters come from this read.
            self.link.data.show_saved_posters();
        }
        if pulled.watched {
            self.watched.show(&self.link);
        }
        if pulled != Pulled::default() {
            let _ = self.events.send(pulled);
        }
        let tracking = self.link.data.tracking();
        // It stays read, and looking takes all of the history.
        if !tracking.has_read_history()
            && rows::history_read(&self.link, &self.progress, &self.watched).unwrap_or_default()
        {
            tracking.history_read();
        }
        if pulled.library || pulled.progress || pulled.watched {
            tracking.account_changed();
        }
        // The account keeps no titles or artwork with the progress. The tracking services find them.
        if self.progress.ready && (pulled.progress || !std::mem::replace(&mut self.named, true)) {
            tracking.progress_pulled();
        }
    }
}

/// One part failing does not hold the others back; the account closing ends everything.
fn note(before: Step, part: &str, result: Step) -> Step<Step> {
    match result {
        Err(Halt::Gone) => Err(Halt::Gone),
        Err(Halt::Failed(why)) => {
            log::warn!("account sync: {part}: {why}");
            Ok(Err(Halt::Failed(why)))
        }
        Ok(()) => Ok(before),
    }
}

enum Ask {
    Foreground,
    Finish(futures::future::BoxFuture<'static, ()>, oneshot::Sender<()>),
}

/// The running sync of one open profile. Dropping it stops the sync where it is.
pub(crate) struct Sync(mpsc::UnboundedSender<Ask>);

impl Sync {
    /// The sync, the work to run for it, and what it tells the screens. The work ends at once for
    /// a guest.
    pub(crate) fn new(
        accounts: Arc<Accounts>,
        data: Data,
    ) -> (
        Self,
        impl Future<Output = ()> + Send + 'static,
        mpsc::UnboundedReceiver<Pulled>,
    ) {
        Self::paced(accounts, data, PACE)
    }

    fn paced(
        accounts: Arc<Accounts>,
        data: Data,
        pace: Pace,
    ) -> (
        Self,
        impl Future<Output = ()> + Send + 'static,
        mpsc::UnboundedReceiver<Pulled>,
    ) {
        let (asks, inbox) = mpsc::unbounded_channel();
        let (events, pulled) = mpsc::unbounded_channel();
        (Self(asks), run(accounts, data, pace, inbox, events), pulled)
    }

    /// The window returned to the front.
    pub(crate) fn foreground(&self) {
        let _ = self.0.send(Ask::Foreground);
    }

    /// Ends the sync once `writes` are stored and what they left has been sent, or `limit` passed.
    pub(crate) fn finish(
        self,
        writes: impl Future<Output = ()> + Send + 'static,
        limit: Duration,
    ) -> impl Future<Output = ()> + Send + 'static {
        let (done, ended) = oneshot::channel();
        let _ = self.0.send(Ask::Finish(Box::pin(writes), done));
        async move {
            let _ = tokio::time::timeout(limit, ended).await;
        }
    }
}

async fn run(
    accounts: Arc<Accounts>,
    data: Data,
    pace: Pace,
    mut inbox: mpsc::UnboundedReceiver<Ask>,
    events: mpsc::UnboundedSender<Pulled>,
) {
    let Some(user) = accounts.current_user().await.filter(|user| !user.is_anonymous) else {
        return;
    };
    let link = Link { accounts, user, data };
    // Reading them moves the sources an old version kept elsewhere, which is no change of the user.
    let _ = link.data.tracking().settings();
    let mut session = match Session::open(link, events, pace) {
        Ok(session) => session,
        Err(why) => {
            log::warn!("account sync did not start: {why:?}");
            return;
        }
    };
    let link = &session.link;
    let _calendar = link.data.tracking().share_calendar(link.accounts.clone());
    loop {
        let mut returned = false;
        let last = {
            let mut turn = std::pin::pin!(session.turn());
            loop {
                tokio::select! {
                    biased;
                    ask = inbox.recv() => match ask {
                        None => return,
                        Some(Ask::Foreground) => returned = true,
                        Some(Ask::Finish(writes, done)) => break Some((writes, done)),
                    },
                    ended = &mut turn => match ended {
                        Ok(()) => break None,
                        Err(_) => return,
                    },
                }
            }
        };
        if let Some((writes, done)) = last {
            writes.await;
            let _ = session.send().await;
            let _ = done.send(());
            return;
        }
        if returned {
            session.foreground();
        }
    }
}

#[cfg(test)]
mod tests;
