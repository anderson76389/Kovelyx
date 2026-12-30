//! Signing in to a Silo server (`SiloSignInFlow.kt`): its address, a code or a password, and who is
//! watching. The code, the sign-in and the tokens of the profiles stay in the release's own code.
use super::Data;
use nuvio_engines::servers::{
    ServerConnectionView, ServerFailure,
    silo_account::{SiloCodeEnd, SiloProfile, SiloServer, SiloSignInProblem},
};
use nuvio_gpui_tracking::{
    Manager,
    servers_silo::{
        self as release, SiloCodeView, SiloFailure, SiloFinish, SiloFinishError, SiloFinishInput, SiloPoll,
    },
};
use std::{
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::watch, task::AbortHandle};

const POLL_AT_LEAST: i64 = 250;
const POLL_AT_MOST: i64 = 30_000;
const RENEW_FOR: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Step {
    #[default]
    Address,
    Finding,
    Code,
    Password,
    SigningIn,
    Profiles,
    Pin,
    Failed,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Starting,
    Waiting,
    Expired,
    Denied,
    Unavailable,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct State {
    pub(crate) step: Step,
    pub(crate) server: Option<SiloServer>,
    pub(crate) code: Option<SiloCodeView>,
    pub(crate) phase: Phase,
    pub(crate) busy: bool,
    pub(crate) error: Option<ServerFailure>,
    pub(crate) problem: Option<SiloSignInProblem>,
    pub(crate) profiles: Vec<SiloProfile>,
    pub(crate) pin_for: Option<SiloProfile>,
    pub(crate) pin_wrong: bool,
    pub(crate) connected: Option<ServerConnectionView>,
}
impl State {
    fn at(step: Step) -> Self {
        Self {
            step,
            ..Self::default()
        }
    }
    fn clear_error(&mut self) {
        self.error = None;
        self.problem = None;
    }
    fn with_error(&mut self, why: SiloFailure) {
        self.error = Some(why.failure);
        self.problem = why.problem;
    }
    /// The server's name, or that of all of them.
    pub(crate) fn name(&self) -> &str {
        self.server.as_ref().map_or("Silo", |server| &server.name)
    }
}

type Job = Arc<Mutex<Option<AbortHandle>>>;
/// One sign-in. It has to be left when it is not shown any more.
#[derive(Clone)]
pub(crate) struct Flow {
    data: Data,
    state: Arc<watch::Sender<State>>,
    /// Waiting for the code goes on while the password is written instead.
    code: Job,
    work: Job,
    runtime: Handle,
}
fn stop(job: &Job) {
    if let Some(task) = job.lock().unwrap_or_else(PoisonError::into_inner).take() {
        task.abort();
    }
}

/// A command of the release that takes the sign-in it keeps.
macro_rules! ask {
    ($flow:expr, $command:ident $(, $more:expr)*) => {{
        let tracking = $flow.data.tracking();
        let shell = tracking.app();
        release::$command(tracking.app(), tracking.api(), shell.state() $(, $more)*).await
    }};
}

impl Flow {
    /// Does `work` in the place of what `job` was doing.
    fn run(&self, job: &Job, work: impl Future<Output = ()> + Send + 'static) {
        let task = self.runtime.spawn(work).abort_handle();
        let before = job.lock().unwrap_or_else(PoisonError::into_inner).replace(task);
        if let Some(before) = before {
            before.abort();
        }
    }
    /// `start`: goes on with a code that was still waiting when the app was closed.
    pub(crate) fn start(data: Data, runtime: Handle) -> Self {
        let flow = Self {
            data,
            state: Arc::new(watch::channel(State::default()).0),
            code: Job::default(),
            work: Job::default(),
            runtime,
        };
        flow.run(&flow.work, flow.clone().resume());
        flow
    }
    pub(crate) fn news(&self) -> watch::Receiver<State> {
        self.state.subscribe()
    }
    pub(crate) fn state(&self) -> State {
        self.state.borrow().clone()
    }
    async fn resume(self) {
        let api = || self.data.tracking().api();
        let Some(saved) = release::servers_silo_pending(api()).await else {
            return;
        };
        if saved.expires_at_ms <= super::now() {
            return release::servers_silo_clear_pending(api());
        }
        self.state.send_replace(State::at(Step::Finding));
        let found = ask!(self, servers_silo_find, saved.address);
        let app = self.data.tracking().app();
        let code = match &found {
            Ok(_) => release::servers_silo_resume_pending(api(), app.state()),
            Err(_) => {
                release::servers_silo_clear_pending(api());
                None
            }
        };
        let (Ok(server), Some(code)) = (found, code) else {
            self.state.send_replace(State::default());
            return;
        };
        self.state.send_replace(State {
            server: Some(server),
            code: Some(code.clone()),
            phase: Phase::Waiting,
            ..State::at(Step::Code)
        });
        self.run(&self.code, self.clone().codes(Some(code)));
    }

    pub(crate) fn find(&self, address: &str) {
        let address = address.trim().to_owned();
        if address.is_empty() || self.state.borrow().step == Step::Finding {
            return;
        }
        self.state.send_replace(State::at(Step::Finding));
        let flow = self.clone();
        self.run(&self.work, async move {
            match ask!(flow, servers_silo_find, address) {
                Ok(server) => {
                    let (code, password) = (server.code_sign_in, server.password_sign_in);
                    flow.state.send_replace(State {
                        server: Some(server),
                        ..State::at(Step::Code)
                    });
                    if code {
                        flow.start_code();
                    } else if password {
                        flow.use_password();
                    } else {
                        flow.state.send_modify(|state| state.phase = Phase::Unavailable);
                    }
                }
                Err(why) => {
                    let mut state = State::default();
                    state.with_error(why);
                    flow.state.send_replace(state);
                }
            }
        });
    }
    /// Returns whether the address can be written again.
    pub(crate) fn back_to_address(&self) -> bool {
        if self.state.borrow().busy {
            return false;
        }
        self.withdraw_code();
        stop(&self.code);
        self.state.send_replace(State::default());
        true
    }
    pub(crate) fn new_code(&self) {
        self.state.send_modify(|state| {
            state.step = Step::Code;
            state.clear_error();
        });
        self.start_code();
    }
    pub(crate) fn use_code(&self) {
        let state = self.state();
        if state.busy || state.server.is_none_or(|server| !server.code_sign_in) {
            return;
        }
        if state.code.is_some() && state.phase == Phase::Waiting {
            self.state.send_modify(|state| {
                state.step = Step::Code;
                state.clear_error();
            });
        } else {
            self.new_code();
        }
    }
    pub(crate) fn use_password(&self) {
        self.state.send_modify(|state| {
            if state
                .server
                .as_ref()
                .is_some_and(|server| server.password_sign_in)
            {
                state.step = Step::Password;
                state.busy = false;
                state.clear_error();
            }
        });
    }

    fn start_code(&self) {
        self.state.send_modify(|state| {
            state.code = None;
            state.phase = Phase::Starting;
        });
        self.run(&self.code, self.clone().codes(None));
    }
    /// Codes that run out unseen are replaced for a while; one that someone opened is not.
    async fn codes(self, mut first: Option<SiloCodeView>) {
        let started = Instant::now();
        loop {
            let code = match first.take() {
                Some(code) => code,
                None => match ask!(self, servers_silo_start_code) {
                    Ok(code) => code,
                    Err(why) => {
                        self.state.send_modify(|state| {
                            state.phase = if why.failure == ServerFailure::NotFound {
                                Phase::Unavailable
                            } else {
                                Phase::Expired
                            };
                            state.with_error(why);
                        });
                        return;
                    }
                },
            };
            self.state.send_modify(|state| {
                state.code = Some(code.clone());
                state.phase = Phase::Waiting;
                state.clear_error();
            });
            let (end, opened) = self.approved(&code).await;
            let Some(end) = end else {
                return self.signed_in(true).await;
            };
            release::servers_silo_clear_pending(self.data.tracking().api());
            if end == SiloCodeEnd::Expired && !opened && started.elapsed() < RENEW_FOR {
                let _ = ask!(self, servers_silo_cancel_code);
                continue;
            }
            self.state.send_modify(|state| {
                state.phase = match end {
                    SiloCodeEnd::Expired | SiloCodeEnd::Used => Phase::Expired,
                    _ => Phase::Denied,
                }
            });
            return;
        }
    }
    /// Why the code ended, or nothing once it was approved, and whether somebody opened it. A check
    /// that fails is made again, more slowly, until the code runs out.
    async fn approved(&self, code: &SiloCodeView) -> (Option<SiloCodeEnd>, bool) {
        let (mut wait, mut slower) = (0, code.poll_every_ms);
        let (mut deadline, mut seen) = (code.expires_at_ms, false);
        loop {
            if wait > 0 {
                let wait = wait.min((deadline - super::now()).max(POLL_AT_LEAST));
                tokio::time::sleep(Duration::from_millis(wait as u64)).await;
            }
            if super::now() >= deadline {
                return (Some(SiloCodeEnd::Expired), seen);
            }
            match ask!(self, servers_silo_poll_code) {
                Err(_) => {
                    wait = slower;
                    slower = (slower * 2).min(POLL_AT_MOST);
                }
                Ok(SiloPoll::Waiting {
                    opened,
                    expires_at_ms,
                    poll_after_ms,
                }) => {
                    slower = code.poll_every_ms;
                    deadline = deadline.max(expires_at_ms);
                    seen |= opened;
                    wait = poll_after_ms;
                }
                Ok(SiloPoll::Approved) => return (None, seen),
                Ok(SiloPoll::Ended { reason }) => return (Some(reason), seen),
            }
        }
    }

    pub(crate) fn password(&self, user: &str, password: String) {
        let user = user.trim().to_owned();
        let ready = {
            let state = self.state.borrow();
            state.server.is_some() && !state.busy && !user.is_empty() && !password.is_empty()
        };
        if !ready {
            return;
        }
        self.state.send_modify(|state| {
            state.busy = true;
            state.clear_error();
        });
        let flow = self.clone();
        self.run(&self.work, async move {
            match ask!(flow, servers_silo_password, user, password) {
                Ok(()) => flow.signed_in(false).await,
                Err(why) => flow.state.send_modify(|state| {
                    state.busy = false;
                    state.with_error(why);
                }),
            }
        });
    }
    async fn signed_in(self, by_code: bool) {
        if !by_code {
            self.withdraw_code();
            stop(&self.code);
        }
        self.state.send_modify(|state| {
            state.step = Step::SigningIn;
            state.busy = true;
            state.clear_error();
        });
        let found = match ask!(self, servers_silo_profiles) {
            Ok(found) => found,
            Err(why) => return self.fail(why),
        };
        self.state.send_modify(|state| {
            state.profiles.clone_from(&found);
            state.busy = false;
        });
        match found.as_slice() {
            [only] if only.has_pin => self.ask_pin(only),
            [only] => self.finish(only, None),
            _ => self.state.send_modify(|state| state.step = Step::Profiles),
        }
    }
    fn ask_pin(&self, profile: &SiloProfile) {
        self.state.send_modify(|state| {
            state.step = Step::Pin;
            state.pin_for = Some(profile.clone());
            state.pin_wrong = false;
            state.clear_error();
        });
    }
    pub(crate) fn pick_profile(&self, id: &str) {
        let state = self.state();
        let profile = state.profiles.iter().find(|profile| profile.id == id);
        let Some(profile) = profile.filter(|_| !state.busy) else {
            return;
        };
        if profile.has_pin {
            self.ask_pin(profile);
        } else {
            self.finish(profile, None);
        }
    }
    pub(crate) fn back_to_profiles(&self) {
        self.state.send_modify(|state| {
            if !state.busy && state.profiles.len() > 1 {
                state.step = Step::Profiles;
                state.pin_for = None;
                state.pin_wrong = false;
                state.clear_error();
            }
        });
    }
    pub(crate) fn submit_pin(&self, pin: &str) {
        let state = self.state();
        let pin = pin.trim();
        if let Some(profile) = state.pin_for.filter(|_| !state.busy && !pin.is_empty()) {
            self.finish(&profile, Some(pin.to_owned()));
        }
    }
    /// `submitPin` and `finish`: with a PIN its step stays until the server accepts it.
    fn finish(&self, profile: &SiloProfile, pin: Option<String>) {
        let input = SiloFinishInput {
            profile_id: profile.id.clone(),
            pin,
        };
        let by_pin = input.pin.is_some();
        self.state.send_modify(|state| {
            state.busy = true;
            state.pin_wrong = false;
            state.clear_error();
            if !by_pin {
                state.step = Step::SigningIn;
            }
        });
        let flow = self.clone();
        self.run(&self.work, async move {
            let done = ask!(flow, servers_silo_finish, input);
            match done {
                Ok(SiloFinish::Connected { connection }) => {
                    flow.data.engines.servers.clear();
                    flow.state.send_modify(|state| {
                        state.busy = false;
                        state.connected = Some(connection);
                    });
                }
                Ok(SiloFinish::WrongPin) => flow.state.send_modify(|state| {
                    state.busy = false;
                    state.pin_wrong = true;
                }),
                Err(SiloFinishError::Cancelled) => flow.state.send_modify(|state| state.busy = false),
                Err(SiloFinishError::Failure(why)) if by_pin => flow.state.send_modify(|state| {
                    state.busy = false;
                    state.with_error(why);
                }),
                Err(SiloFinishError::Failure(why)) => {
                    let _ = ask!(flow, servers_silo_close, false);
                    flow.fail(why);
                }
            }
        });
    }

    /// The server is told that nobody will approve the code any more.
    fn withdraw_code(&self) {
        let waiting = {
            let state = self.state.borrow();
            state.server.is_some() && state.code.is_some() && state.phase == Phase::Waiting
        };
        if waiting {
            self.state.send_modify(|state| state.code = None);
            let flow = self.clone();
            self.runtime.spawn(async move {
                let _ = ask!(flow, servers_silo_cancel_code);
            });
        }
    }
    fn fail(&self, why: SiloFailure) {
        self.state.send_modify(|state| {
            state.step = Step::Failed;
            state.busy = false;
            state.with_error(why);
        });
    }
    /// The user left (`close`), so a code that still waits is withdrawn, or the sign-in is done.
    pub(crate) fn close(&self) {
        stop(&self.code);
        stop(&self.work);
        let flow = self.clone();
        self.runtime.spawn(async move {
            let _ = ask!(flow, servers_silo_close, true);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::media_servers::tests::TURN;
    use serde_json::{Value, json};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    fn answer(path: &str, body: &Value) -> (u16, Value) {
        let user = json!({"id": "u1", "username": "somebody"});
        let tokens = json!({"access_token": "a", "refresh_token": "r", "expires_in": 900, "user": user});
        match path.trim_start_matches("/api/v2") {
            "/system/info" => (200, json!({"api_major": 2})),
            "/system/identity" => (200, json!({"server_id": "silo-1"})),
            "/theme/branding" => (200, json!({"server_name": "Attic"})),
            "/auth/providers" => (200, json!({"password_login": true})),
            "/auth/device/capability" => (200, json!({"state": "off"})),
            "/auth/login" if body["password"] == "right" => (200, tokens),
            "/profiles" => {
                let grown = json!({"id": "p1", "name": "One", "has_pin": true});
                (
                    200,
                    json!({"items": [grown, {"id": "p2", "name": "Two", "is_child": true}]}),
                )
            }
            "/profiles/p1/verify-pin" => (200, json!({"valid": body["pin"] == "1234", "profile_token": "p"})),
            "/user/libraries" => {
                let films = json!({"id": "l1", "name": "Films", "type": "movies"});
                (
                    200,
                    json!({"items": [films, {"id": "l2", "name": "Songs", "type": "music"}]}),
                )
            }
            _ => (401, json!({})),
        }
    }
    async fn serve() -> String {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", socket.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                tokio::spawn(async move {
                    let mut stream = BufReader::new(stream);
                    let (mut first, mut length) = (String::new(), 0);
                    stream.read_line(&mut first).await.unwrap();
                    loop {
                        let mut line = String::new();
                        stream.read_line(&mut line).await.unwrap();
                        if line.trim().is_empty() {
                            break;
                        }
                        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).await.unwrap();
                    let body = serde_json::from_slice(&body).unwrap_or_default();
                    let path = first.split_whitespace().nth(1).unwrap_or_default();
                    let (status, reply) = answer(path, &body);
                    let reply = reply.to_string();
                    let head = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n");
                    let head = format!(
                        "{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        reply.len()
                    );
                    let _ = stream.write_all((head + &reply).as_bytes()).await;
                });
            }
        });
        base
    }

    #[tokio::test]
    async fn a_password_and_a_pin_lead_to_the_libraries_of_a_profile() {
        let _turn = TURN.lock().await;
        let base = serve().await;
        let db = Arc::new(nuvio_storage::Database::open_in_memory().unwrap());
        let data = Data::new(db, 1, 1).unwrap();
        let flow = Flow::start(data.clone(), Handle::current());
        let mut news = flow.news();
        let mut until = async |ready: fn(&State) -> bool| {
            let wait = news.wait_for(|state| ready(state));
            let state = tokio::time::timeout(Duration::from_secs(10), wait).await;
            state.unwrap().unwrap().clone()
        };
        flow.find(&base);
        // It offers no codes, so the password is asked for at once.
        let state = until(|state| state.step == Step::Password).await;
        assert_eq!(state.name(), "Attic");
        flow.password("somebody", "wrong".into());
        let state = until(|state| state.error.is_some()).await;
        assert_eq!((state.step, state.busy), (Step::Password, false));
        flow.password("somebody", "right".into());
        let state = until(|state| state.step == Step::Profiles).await;
        assert_eq!(state.profiles.len(), 2);
        flow.pick_profile("p1");
        flow.submit_pin("0000");
        until(|state| state.pin_wrong && state.step == Step::Pin).await;
        flow.back_to_profiles();
        assert_eq!(flow.state().step, Step::Profiles);
        flow.pick_profile("p1");
        flow.submit_pin(" 1234 ");
        let server = until(|state| state.connected.is_some()).await.connected.unwrap();
        assert_eq!(
            (server.name.as_str(), server.provider_id.as_str()),
            ("Attic", "silo")
        );
        assert_eq!(server.user_name, "somebody · One");
        // What this app cannot show is left out.
        assert_eq!(server.libraries.len(), 1);
        let saved = data.media_servers().await.unwrap();
        assert_eq!(saved.connections.len(), 1);
        assert!(!format!("{saved:?}").contains("refresh"));
        data.remove_media_server(&server.id).await.unwrap();
        assert!(data.media_servers().await.unwrap().connections.is_empty());
    }
}
