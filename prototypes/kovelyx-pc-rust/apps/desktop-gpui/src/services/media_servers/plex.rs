//! Signing in to Plex (`PlexSignInFlow.kt`): a page of plex.tv or a code, then the server, the user of
//! the Plex Home and a PIN. Every sign-in token stays in the release's own code.
use super::Data;
use nuvio_engines::servers::{
    ServerConnectionView, ServerFailure,
    plex_account::{PlexHomeUser, PlexPin},
};
use nuvio_gpui_tracking::{
    Manager,
    servers_plex::{
        self as release, PlexFinish, PlexFinishError, PlexFinishInput, PlexPinCheck, PlexServerView,
        PlexSignInSession,
    },
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::watch, task::AbortHandle};

const POLL: Duration = Duration::from_secs(2);
const POLL_AT_MOST: Duration = Duration::from_secs(15);
/// Codes last a few minutes, so new ones keep coming for a while when nobody approves one.
const RENEW_FOR: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Step {
    #[default]
    Code,
    Servers,
    Users,
    Pin,
    SigningIn,
    Failed,
}
/// Where the account is signed in to: here, or on another device with a code.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Browser,
    Link,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Starting,
    Waiting,
    Expired,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    pub(crate) step: Step,
    pub(crate) mode: Mode,
    pub(crate) phase: Phase,
    pub(crate) code: Option<String>,
    pub(crate) page: Option<String>,
    /// The page was opened from here.
    pub(crate) opened: bool,
    pub(crate) account: Option<String>,
    pub(crate) servers: Vec<PlexServerView>,
    /// How each server can be reached is still being found out.
    pub(crate) reaching: bool,
    pub(crate) server: Option<PlexServerView>,
    pub(crate) users: Vec<PlexHomeUser>,
    pub(crate) pin_for: Option<PlexHomeUser>,
    pub(crate) pin_wrong: bool,
    pub(crate) busy: bool,
    pub(crate) error: Option<ServerFailure>,
    pub(crate) connected: Option<ServerConnectionView>,
}

/// One sign-in. It has to be closed when it is not shown any more.
#[derive(Clone)]
pub(crate) struct Flow {
    data: Data,
    state: Arc<watch::Sender<State>>,
    job: Arc<Mutex<Option<AbortHandle>>>,
    runtime: Handle,
}
impl Flow {
    /// `start`: goes on with a page that was still waiting from before, or begins a new one.
    pub(crate) fn start(data: Data, runtime: Handle) -> Self {
        let flow = Self {
            data,
            state: Arc::new(watch::channel(State::default()).0),
            job: Arc::default(),
            runtime,
        };
        flow.run(async |flow: Self| {
            let (app, api) = flow.release();
            let saved = release::servers_plex_pending(app, api).await;
            let saved = saved.filter(|saved| saved.pin.expires_at_ms > super::now());
            let saved = saved.map(|saved| {
                flow.state.send_modify(|state| state.page = saved.auth_page);
                saved.pin
            });
            flow.codes(Mode::Browser, saved).await;
        });
        flow
    }
    pub(crate) fn news(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }
    pub(crate) fn state(&self) -> State {
        self.state.borrow().clone()
    }

    fn release(&self) -> (nuvio_gpui_tracking::AppHandle, nuvio_gpui_tracking::ActiveApi) {
        (self.data.tracking().app(), self.data.tracking().api())
    }
    /// Does `work` in the place of what was being done.
    fn run<F>(&self, work: impl FnOnce(Self) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let task = self.runtime.spawn(work(self.clone())).abort_handle();
        let before = self
            .job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(task);
        if let Some(before) = before {
            before.abort();
        }
    }

    pub(crate) fn new_code(&self, mode: Mode) {
        self.state.send_replace(State {
            mode,
            ..State::default()
        });
        self.run(async move |flow: Self| {
            release::servers_plex_clear_pending(flow.release().1).await;
            flow.codes(mode, None).await;
        });
    }
    async fn codes(self, mode: Mode, mut first: Option<PlexPin>) {
        let started = Instant::now();
        while started.elapsed() < RENEW_FOR {
            let pin = match first.take() {
                Some(pin) => pin,
                None => {
                    let (app, api) = self.release();
                    let shell = app.clone();
                    let session = shell.state::<PlexSignInSession>();
                    match release::servers_plex_start_pin(app, api, session, mode == Mode::Browser).await {
                        Ok(view) => {
                            self.state.send_modify(|state| state.page = view.auth_page);
                            view.pin
                        }
                        Err(why) => return self.fail(why),
                    }
                }
            };
            self.state.send_modify(|state| {
                state.code = Some(pin.code.clone());
                state.phase = Phase::Waiting;
                state.error = None;
            });
            if self.approved(&pin).await {
                return self.linked().await;
            }
        }
        release::servers_plex_clear_pending(self.release().1).await;
        self.state.send_modify(|state| state.phase = Phase::Expired);
    }
    /// A check that fails is made again, more slowly, until the code runs out.
    async fn approved(&self, pin: &PlexPin) -> bool {
        let mut wait = POLL;
        while super::now() < pin.expires_at_ms {
            tokio::time::sleep(wait).await;
            let (app, api) = self.release();
            let shell = app.clone();
            match release::servers_plex_check_pin(app, api, shell.state(), pin.clone()).await {
                Ok(PlexPinCheck::Linked) => return true,
                Ok(PlexPinCheck::Expired) => return false,
                Ok(PlexPinCheck::Waiting) => wait = POLL,
                Err(_) => wait = (wait * 2).min(POLL_AT_MOST),
            }
        }
        false
    }
    async fn linked(self) {
        self.state.send_modify(|state| {
            state.step = Step::Servers;
            state.reaching = true;
        });
        let (app, api) = self.release();
        let shell = app.clone();
        match release::servers_plex_account(app.clone(), api, shell.state()).await {
            Ok(account) => self.state.send_modify(|state| {
                state.account = Some(account.account_name);
                state.servers = account.servers;
            }),
            Err(why) => return self.fail(why),
        }
        match release::servers_plex_reach(app, self.release().1, shell.state()).await {
            Ok(reached) => self.state.send_modify(|state| {
                state.users = reached.users;
                state.servers = reached.servers;
                state.reaching = false;
            }),
            Err(why) => return self.fail(why),
        }
        let only = match self.state.borrow().servers.as_slice() {
            [only] => Some(only.machine_id.clone()),
            _ => None,
        };
        if let Some(only) = only {
            self.pick_server(&only);
        }
    }

    pub(crate) fn pick_server(&self, id: &str) {
        let state = self.state();
        let server = state.servers.iter().find(|server| server.machine_id == id);
        let Some(server) = server.filter(|server| !state.busy && reachable(server)) else {
            return;
        };
        self.state.send_modify(|state| {
            state.server = Some(server.clone());
            state.error = None;
        });
        match state.users.as_slice() {
            [] => self.finish(None, None),
            [only] if only.has_pin => self.ask_pin(only),
            [only] => self.finish(Some(only), None),
            _ => self.state.send_modify(|state| state.step = Step::Users),
        }
    }
    pub(crate) fn pick_user(&self, uuid: &str) {
        let state = self.state();
        let user = state.users.iter().find(|user| user.uuid == uuid);
        let Some(user) = user.filter(|_| state.server.is_some() && !state.busy) else {
            return;
        };
        if user.has_pin {
            self.ask_pin(user);
        } else {
            self.finish(Some(user), None);
        }
    }
    fn ask_pin(&self, user: &PlexHomeUser) {
        self.state.send_modify(|state| {
            state.step = Step::Pin;
            state.pin_for = Some(user.clone());
            state.pin_wrong = false;
            state.error = None;
        });
    }
    pub(crate) fn submit_pin(&self, pin: &str) {
        let state = self.state();
        let pin = pin.trim();
        if state.step == Step::Pin && !state.busy && !pin.is_empty() {
            self.finish(state.pin_for.as_ref(), Some(pin.to_owned()));
        }
    }
    /// One step back, if there is one.
    pub(crate) fn back(&self) {
        self.state.send_modify(|state| {
            if state.busy {
                return;
            }
            state.step = match state.step {
                Step::Pin if state.users.len() > 1 => Step::Users,
                Step::Pin | Step::Users => Step::Servers,
                step => step,
            };
            state.pin_for = None;
            state.pin_wrong = false;
            state.error = None;
        });
    }
    /// `finish`: with a PIN its step stays until plex.tv accepts it.
    fn finish(&self, user: Option<&PlexHomeUser>, pin: Option<String>) {
        let state = self.state();
        let Some(server) = state.server else { return };
        let (before, input) = (
            state.step,
            PlexFinishInput {
                machine_id: server.machine_id,
                user_uuid: user.map(|user| user.uuid.clone()),
                pin,
            },
        );
        self.state.send_modify(|state| {
            state.busy = true;
            state.pin_wrong = false;
            state.error = None;
            if input.pin.is_none() {
                state.step = Step::SigningIn;
            }
        });
        self.run(async move |flow: Self| {
            let (app, api) = flow.release();
            let shell = app.clone();
            let done = release::servers_plex_finish(app, api, shell.state(), input).await;
            if matches!(done, Ok(PlexFinish::Connected { .. })) {
                flow.data.engines.servers.clear();
            }
            flow.state.send_modify(|state| {
                state.busy = false;
                match done {
                    Ok(PlexFinish::Connected { connection }) => state.connected = Some(connection),
                    Ok(PlexFinish::WrongPin) => state.pin_wrong = true,
                    Err(why) => {
                        state.step = before;
                        state.error = match why {
                            PlexFinishError::Cancelled => None,
                            PlexFinishError::Failure(why) => Some(why),
                        };
                    }
                }
            });
        });
    }
    fn fail(&self, why: ServerFailure) {
        self.state.send_modify(|state| {
            state.step = Step::Failed;
            state.busy = false;
            state.reaching = false;
            state.error = Some(why);
        });
    }

    pub(crate) fn open_page(&self) -> Option<String> {
        let page = self.state.borrow().page.clone()?;
        self.state.send_modify(|state| state.opened = true);
        Some(page)
    }
    /// A page that is waiting can be gone on with the next time.
    pub(crate) fn close(&self) {
        if let Some(job) = self.job.lock().unwrap_or_else(PoisonError::into_inner).take() {
            job.abort();
        }
        let app = self.release().0;
        release::servers_plex_close(app.state());
    }
}
pub(crate) fn reachable(server: &PlexServerView) -> bool {
    server.reach != nuvio_engines::servers::plex_account::PlexReach::Offline
}
