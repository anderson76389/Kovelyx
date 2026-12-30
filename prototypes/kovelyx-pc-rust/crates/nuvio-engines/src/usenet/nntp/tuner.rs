//! `NntpProviderTuner.kt`: measures, with real articles, the connection limit of a provider
//! account and the port and connection allowance that download fastest on this network. Runs on
//! demand from settings; playback only uses what the user then applies.
//!
//! Nothing here logs: server replies can echo the username (some in lower case in the `281`
//! reply), so no reply, host or credential leaves this module. A run reports numbers and
//! categories only (`tuning.rs`).

use std::io;
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rand::Rng;

use super::tester::{NntpProviderTester, NntpSession, OpenResult, UsenetProviderTestResult};
use crate::usenet::model::{USER_AGENT, UsenetProvider, nuvio_user_agent};
use crate::usenet::tuning::{TuneFailure, TuneOutcome, TunePhase, TuneProgress, TuneReading, TuneResult};

/// `TunePlan`: the decisions of a tuning run, kept apart from the network so they can be tested.
///
/// The limit check finds how many connections the account really accepts: a connection allowance
/// above it gets refusals, and the engine keeps retrying them during playback. The port and
/// connection rounds then measure download speed with real articles.
pub mod plan {
    use std::sync::LazyLock;

    use regex::Regex;

    use crate::usenet::model::UsenetProvider;
    use crate::usenet::tuning::TuneReading;

    /// At most this many connections are opened to find the limit, unless the allowance is higher.
    pub const PROBE_CAP: i32 = 100;
    pub const MAX_PROBE: i32 = 200;
    /// Connections opened together before confirming a refusal with one more sign-in.
    pub const PROBE_BATCH: i32 = 8;
    /// Connections used to compare ports: few enough to leave the line room, enough to fill most.
    pub const PORT_CONNECTIONS: i32 = 8;
    /// Readings within this share of the best are as fast.
    pub const GOOD_ENOUGH: f64 = 0.95;
    /// Another port must be this much faster than the current one to replace it.
    pub const PORT_WIN: f64 = 1.10;
    /// A step adding less than this over the best so far counts as no gain; two in a row end the round.
    pub const GAIN: f64 = 1.03;
    const LADDER: [i32; 13] = [4, 8, 12, 16, 24, 32, 48, 64, 80, 100, 128, 160, 200];

    pub fn probe_cap(allowance: i32) -> i32 {
        PROBE_CAP.max(allowance).min(MAX_PROBE)
    }

    /// Connections that may be used: the limit less a tenth (at least one), so a second device or
    /// a slot the server has not yet freed does not cause refusals. Without a limit, what was tried.
    pub fn usable(limit: Option<i32>, tried: i32) -> i32 {
        match limit {
            None => tried,
            Some(limit) => 1.max(limit - 1.max(limit / 10)),
        }
    }

    /// The counts the connection round measures, up to [`usable`].
    pub fn ladder(usable: i32) -> Vec<i32> {
        let mut counts: Vec<i32> = LADDER.iter().copied().filter(|&count| count < usable).collect();
        if !counts.contains(&usable) {
            counts.push(usable);
        }
        counts
    }

    /// TLS ports stay TLS: a plain port would send the login unencrypted. The current port first.
    pub fn ports(provider: &UsenetProvider) -> Vec<(i32, bool)> {
        let others: &[(i32, bool)] = if provider.tls {
            &[(563, true), (443, true)]
        } else {
            &[(119, false)]
        };
        let mut ports = vec![(provider.port, provider.tls)];
        for &port in others {
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
        ports
    }

    /// `averages`: the average speed of each key, in the order the keys first appear (Kotlin's
    /// `groupBy` keeps it).
    pub fn averages(readings: &[TuneReading], key: impl Fn(&TuneReading) -> i32) -> Vec<(i32, f64)> {
        let mut groups: Vec<(i32, Vec<f64>)> = Vec::new();
        for reading in readings {
            let k = key(reading);
            match groups.iter_mut().find(|(known, _)| *known == k) {
                Some((_, speeds)) => speeds.push(reading.mbps),
                None => groups.push((k, vec![reading.mbps])),
            }
        }
        groups
            .into_iter()
            .map(|(k, speeds)| (k, speeds.iter().sum::<f64>() / speeds.len() as f64))
            .collect()
    }

    /// The value of `key` in an [`averages`] list.
    pub fn speed_of(speeds: &[(i32, f64)], key: i32) -> Option<f64> {
        speeds.iter().find(|(k, _)| *k == key).map(|(_, speed)| *speed)
    }

    /// The fewest connections within [`GOOD_ENOUGH`] of the best average; `None` without a reading.
    pub fn fastest_connections(readings: &[TuneReading]) -> Option<i32> {
        let speeds = averages(readings, |reading| reading.connections);
        let best = speeds.iter().map(|(_, speed)| *speed).reduce(f64::max)?;
        if best <= 0.0 {
            return None;
        }
        speeds
            .iter()
            .filter(|(_, speed)| *speed >= best * GOOD_ENOUGH)
            .map(|(count, _)| *count)
            .min()
    }

    /// The allowance to recommend. With a known `limit` it is never above the usable share of it.
    /// It is not lowered otherwise: unused connections cost nothing and help seeks and slow periods,
    /// and without a refusal there is no evidence of a limit. It is raised when more connections
    /// measured clearly faster.
    pub fn recommend(
        current: i32,
        fastest: i32,
        limit: Option<i32>,
        tried: i32,
        initial: &[(i32, f64)],
        repeats: &[(i32, f64)],
    ) -> i32 {
        let faster_than_current = |speeds: &[(i32, f64)]| -> bool {
            let Some(baseline) = speed_of(speeds, current) else {
                return false;
            };
            let Some(candidate) = speed_of(speeds, fastest) else {
                return false;
            };
            baseline < candidate * GOOD_ENOUGH
        };
        let wanted = if fastest > current && faster_than_current(initial) && faster_than_current(repeats) {
            fastest
        } else {
            current
        };
        match limit {
            None => wanted,
            Some(limit) => wanted.min(usable(Some(limit), tried)),
        }
    }

    /// The counts to measure again before [`recommend`]: the saved and proposed ones, when a raise
    /// is possible. Otherwise none. Without a measured saved count below the `candidate`,
    /// [`recommend`] keeps the saved allowance (within the limit) whatever a repeat measures, so
    /// repeating would only cost data.
    pub fn counts_to_repeat(current: i32, candidate: i32, initial: &[(i32, f64)]) -> Vec<i32> {
        if candidate > current && speed_of(initial, current).is_some() {
            vec![current, candidate]
        } else {
            Vec::new()
        }
    }

    /// Compare working ports at the same number of signed-in connections. `remeasure` measures a
    /// port again with fewer connections; its error ends the choice (a stopped run).
    pub fn pick_port<E>(
        readings: &[TuneReading],
        current: (i32, bool),
        mut remeasure: impl FnMut(&TuneReading, i32) -> Result<Option<TuneReading>, E>,
    ) -> Result<Option<(i32, bool)>, E> {
        let working: Vec<TuneReading> = readings
            .iter()
            .copied()
            .filter(|reading| reading.mbps > 0.0)
            .collect();
        let Some(count) = working.iter().map(|reading| reading.connections).min() else {
            return Ok(None);
        };
        let mut comparable = Vec::new();
        for reading in &working {
            if reading.connections == count {
                comparable.push(*reading);
            } else if let Some(again) = remeasure(reading, count)?.filter(|again| again.connections == count)
            {
                comparable.push(again);
            }
        }
        let is_current = |reading: &TuneReading| reading.port == current.0 && reading.tls == current.1;
        let now = comparable.iter().find(|reading| is_current(reading)).copied();
        // Keep a working current port if its equal-count recheck failed.
        if now.is_none() && working.iter().any(is_current) {
            return Ok(Some(current));
        }
        // Kotlin's `maxBy`: the first of equal maxima.
        let mut best = comparable[0];
        for reading in &comparable[1..] {
            if reading.mbps > best.mbps {
                best = *reading;
            }
        }
        Ok(Some(match now {
            Some(now) if best.mbps < now.mbps * PORT_WIN => current,
            _ => (best.port, best.tls),
        }))
    }

    /// True when the last two steps of a rising round each added less than [`GAIN`] over the best
    /// before them.
    pub fn stop_rising(speeds: &[f64]) -> bool {
        if speeds.len() < 3 {
            return false;
        }
        let no_gain =
            |i: usize| speeds[i] < speeds[..i].iter().copied().fold(f64::NEG_INFINITY, f64::max) * GAIN;
        no_gain(speeds.len() - 1) && no_gain(speeds.len() - 2)
    }

    /// A finished step waits at least this long for the replies still due after QUIT, and at most
    /// [`MAX_DRAIN_MS`].
    pub const MIN_DRAIN_MS: u64 = 3_000;
    pub const MAX_DRAIN_MS: u64 = 15_000;

    /// How long a finished step waits for the replies still in flight after QUIT: twice the time
    /// `pipeline` bodies per connection take at the step's speed, within bounds. Some servers keep
    /// counting a connection closed in the middle of a reply for minutes; past the bound it is
    /// closed anyway.
    pub fn drain_ms(connections: i32, pipeline: i32, body_bytes: f64, bytes_per_second: f64) -> u64 {
        if body_bytes <= 0.0 || bytes_per_second <= 0.0 {
            return MIN_DRAIN_MS;
        }
        let expected_ms =
            f64::from(connections) * f64::from(pipeline) * body_bytes / bytes_per_second * 1000.0;
        // Kotlin's `toLong()` truncates and saturates.
        let doubled = (2.0 * expected_ms) as i64;
        doubled.clamp(MIN_DRAIN_MS as i64, MAX_DRAIN_MS as i64) as u64
    }

    static SEGMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"<segment\b[^>]*>\s*<?([^<>\s]+?)>?\s*</segment>").expect("segment pattern")
    });

    /// Message ids of an NZB's segments, in order.
    pub fn message_ids(nzb: &str) -> Vec<String> {
        SEGMENT
            .captures_iter(nzb)
            .map(|captures| captures[1].to_owned())
            .collect()
    }
}

/// `NntpProviderTuner.TEST_NZB_URL`: upstream's public test NZB, kept current by its publisher:
/// about 1 GB in 1561 articles posted for speed tests. The one real service URL in the Usenet
/// port, by the user's decision of 2026-12-19 to port the tuner 1:1; see `docs/archive/PARITY_LEDGER.md`.
pub const TEST_NZB_URL: &str = "https://sabnzbd.org/tests/test_download_1GB.nzb";
pub const STEP: Duration = Duration::from_millis(8_000);
pub const SETTLE: Duration = Duration::from_millis(2_500);
pub const WARMUP: Duration = Duration::from_millis(1_500);
const MIN_STEP: Duration = Duration::from_millis(3_000);
const POLL: Duration = Duration::from_millis(100);
/// A step on a fast line ends early once this much was measured, to spare block accounts.
const MAX_STEP_BYTES: i64 = 250 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_millis(15_000);
pub const MIN_ARTICLES: usize = 50;
/// Missing articles are judged once this many replies arrived.
const MISSING_SAMPLE: i32 = 10;
/// How long idle sessions being signed out wait for their goodbyes, all together.
const SIGN_OUT: Duration = Duration::from_millis(2_000);
const MAX_NZB_BYTES: usize = 4 * 1024 * 1024;
/// How often a wait looks again at what it waits for, besides being woken.
const WAIT_SLICE: Duration = Duration::from_millis(50);

/// A run was stopped (upstream's `InterruptedException`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interrupted;

#[derive(Default)]
struct CancelFlags {
    /// Upstream's thread interrupt: taken by the first wait that sees it.
    interrupt: bool,
    /// The run was stopped (upstream's cancelled coroutine); stays set.
    cancelled: bool,
}

#[derive(Default)]
struct CancelShared {
    flags: Mutex<CancelFlags>,
    wake: Condvar,
}

/// Stops a tuning run, as cancelling upstream's coroutine interrupts the run's thread
/// (`runInterruptible`): the wait in progress, or the next one, ends with [`Interrupted`], and the
/// run then signs out and closes every connection before it returns.
#[derive(Clone, Default)]
pub struct TuneCancel(Arc<CancelShared>);

impl TuneCancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        let mut flags = self.flags();
        flags.interrupt = true;
        flags.cancelled = true;
        self.0.wake.notify_all();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flags().cancelled
    }

    fn flags(&self) -> MutexGuard<'_, CancelFlags> {
        self.0.flags.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes the waits, after something they wait for changed.
    fn notify(&self) {
        let _flags = self.flags();
        self.0.wake.notify_all();
    }

    /// Waits until `ready` or `deadline`: `Ok(true)` when ready, `Ok(false)` at the deadline. An
    /// `interruptible` wait ends with [`Interrupted`] once the run is stopped.
    fn wait(
        &self,
        deadline: Option<Instant>,
        interruptible: bool,
        ready: impl Fn() -> bool,
    ) -> Result<bool, Interrupted> {
        let mut flags = self.flags();
        loop {
            if interruptible && flags.interrupt {
                flags.interrupt = false;
                return Err(Interrupted);
            }
            if ready() {
                return Ok(true);
            }
            let now = Instant::now();
            let slice = match deadline {
                Some(deadline) if deadline <= now => return Ok(false),
                Some(deadline) => (deadline - now).min(WAIT_SLICE),
                None => WAIT_SLICE,
            };
            flags = self
                .0
                .wake
                .wait_timeout(flags, slice)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// `Thread.sleep`, which a stop interrupts.
    fn sleep(&self, duration: Duration) -> Result<(), Interrupted> {
        self.wait(Some(Instant::now() + duration), true, || false)
            .map(|_| ())
    }
}

/// Where the test articles come from: upstream's test NZB, or what a test gives.
pub type TestArticles = Arc<dyn Fn() -> io::Result<Vec<String>> + Send + Sync>;

/// `NntpProviderTuner`.
pub struct NntpProviderTuner {
    tester: NntpProviderTester,
    test_articles: TestArticles,
    step: Duration,
    settle: Duration,
    warmup: Duration,
    /// A restart may arrive while cancellation is still releasing the previous provider slots.
    run_lock: Mutex<()>,
}

impl NntpProviderTuner {
    pub fn new(tester: NntpProviderTester) -> Self {
        Self::with(tester, Arc::new(download_test_articles), STEP, SETTLE, WARMUP)
    }

    pub fn with(
        tester: NntpProviderTester,
        test_articles: TestArticles,
        step: Duration,
        settle: Duration,
        warmup: Duration,
    ) -> Self {
        Self {
            tester,
            test_articles,
            step,
            settle,
            warmup,
            run_lock: Mutex::new(()),
        }
    }

    /// `tune`: blocking, so run it off the async runtime. `None` when `cancel` stopped it; every
    /// connection is signed out and closed by then. `pipeline` is the engine's requests in flight
    /// per connection.
    pub fn tune(
        &self,
        provider: &UsenetProvider,
        allow_private_network: bool,
        pipeline: i32,
        cancel: &TuneCancel,
        on_progress: &(dyn Fn(TuneProgress) + Sync),
    ) -> Option<TuneOutcome> {
        let _run = self.run_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if cancel.is_cancelled() {
            return None;
        }
        let mut run = Run {
            tuner: self,
            provider: provider.clone(),
            allow_private: allow_private_network,
            pipeline: pipeline.max(1),
            cancel,
            on_progress,
            readings: Vec::new(),
            downloaded: 0,
            addresses: Vec::new(),
            articles: Arc::new(Vec::new()),
            next: Arc::new(AtomicI32::new(0)),
            failure: None,
        };
        let outcome = run.execute().ok();
        // A stopped run's result is dropped, as a cancelled coroutine's is.
        if cancel.is_cancelled() { None } else { outcome }
    }
}

/// The per-step counters the download workers share.
#[derive(Default)]
struct StepCounters {
    received: AtomicI64,
    bodies: AtomicI32,
    answered: AtomicI32,
    missing: AtomicI32,
    ending: AtomicBool,
    alive: AtomicUsize,
}

/// The connections of one batch being opened, so a stop can close those still signing in.
#[derive(Default)]
struct BatchState {
    /// Stopped: no more connections, and one that signs in now is signed out by its own thread.
    cancelled: bool,
    sockets: Vec<Vec<TcpStream>>,
    results: Vec<Option<OpenResult>>,
}

struct Batch {
    state: Mutex<BatchState>,
    done: AtomicUsize,
}

fn unreachable_result() -> OpenResult {
    OpenResult {
        result: UsenetProviderTestResult::Unreachable,
        session: None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Run<'a> {
    tuner: &'a NntpProviderTuner,
    provider: UsenetProvider,
    allow_private: bool,
    pipeline: i32,
    cancel: &'a TuneCancel,
    on_progress: &'a (dyn Fn(TuneProgress) + Sync),
    readings: Vec<TuneReading>,
    downloaded: i64,
    addresses: Vec<SocketAddr>,
    articles: Arc<Vec<String>>,
    next: Arc<AtomicI32>,
    failure: Option<TuneFailure>,
}

impl Run<'_> {
    fn execute(&mut self) -> Result<TuneOutcome, Interrupted> {
        let tester = &self.tuner.tester;
        match tester.resolve_usable(&self.provider, self.allow_private) {
            Ok(addresses) => self.addresses = addresses,
            Err(unusable) => {
                return Ok(TuneOutcome::Failed {
                    reason: TuneFailure::Connect,
                    connect: Some(unusable),
                });
            }
        }
        // The test articles download while the limit is checked.
        let test_data: Arc<OnceLock<Vec<String>>> = Arc::new(OnceLock::new());
        {
            let test_data = test_data.clone();
            let source = self.tuner.test_articles.clone();
            let cancel = self.cancel.clone();
            let download = move || {
                let articles = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| source()))
                    .ok()
                    .and_then(Result::ok)
                    .unwrap_or_default();
                let _ = test_data.set(articles);
                cancel.notify();
            };
            if let Err(error) = thread::Builder::new()
                .name("usenet-tune-nzb".into())
                .spawn(download)
            {
                log::warn!("Could not start the test data download: {error}");
            }
        }

        // 1. The limit: sign in batch after batch, holding every connection, until one is refused.
        let cap = plan::probe_cap(self.provider.connections);
        let mut held: Vec<NntpSession> = Vec::new();
        let mut limit: Option<i32> = None;
        let provider = self.provider.clone();
        let probe = (|| -> Result<Option<TuneOutcome>, Interrupted> {
            while (held.len() as i32) < cap {
                self.progress(TunePhase::Limit, held.len() as i32, provider.port, provider.tls);
                let batch = self.open_batch(&provider, plan::PROBE_BATCH.min(cap - held.len() as i32))?;
                let refused_in_batch = batch
                    .iter()
                    .any(|opened| opened.result == UsenetProviderTestResult::Refused);
                let failure = batch
                    .iter()
                    .find(|opened| opened.session.is_none())
                    .map(|opened| opened.result);
                held.extend(batch.into_iter().filter_map(|opened| opened.session));
                if let Some(failure) = failure {
                    // The first connection failing is a setup problem, not a limit.
                    if held.is_empty() {
                        return Ok(Some(TuneOutcome::Failed {
                            reason: TuneFailure::Connect,
                            connect: Some(failure),
                        }));
                    }
                    let retry = self.open_batch(&provider, 1)?.pop().expect("one connection");
                    match retry.session {
                        None => {
                            if retry.result == UsenetProviderTestResult::Refused && refused_in_batch {
                                limit = Some(held.len() as i32);
                            }
                            break;
                        }
                        Some(session) => held.push(session),
                    }
                }
            }
            Ok(None)
        })();
        let held_count = held.len() as i32;
        sign_out(held);
        if let Some(failed) = probe? {
            return Ok(failed);
        }
        let tried = limit.map_or(held_count, |limit| limit + 1);
        self.settle()?;

        self.cancel.wait(None, true, || test_data.get().is_some())?;
        let articles = test_data.get().cloned().unwrap_or_default();
        if articles.len() < MIN_ARTICLES {
            return Ok(TuneOutcome::failed(TuneFailure::TestData));
        }
        self.next.store(
            rand::thread_rng().gen_range(0..articles.len()) as i32,
            Ordering::SeqCst,
        );
        self.articles = Arc::new(articles);
        let usable = plan::usable(limit, tried);

        // 2. The port, at a few connections.
        let port_connections = plan::PORT_CONNECTIONS.min(usable);
        for (port, tls) in plan::ports(&self.provider) {
            let reading = self.measure(TunePhase::Port, port, tls, port_connections)?;
            if reading.is_none() && self.failure == Some(TuneFailure::MissingArticles) {
                return Ok(TuneOutcome::failed(TuneFailure::MissingArticles));
            }
        }
        let snapshot = self.readings.clone();
        let current_port = (self.provider.port, self.provider.tls);
        let chosen = plan::pick_port(&snapshot, current_port, |reading, count| {
            self.measure(TunePhase::Port, reading.port, reading.tls, count)
        })?;
        let Some((port, tls)) = chosen else {
            return Ok(TuneOutcome::failed(self.failure.unwrap_or(TuneFailure::TooSlow)));
        };

        // 3. The connection count on that port, rising until more stop helping or the limit is reached.
        let mut rising = Vec::new();
        for count in plan::ladder(usable) {
            let reading = self.measure(TunePhase::Connections, port, tls, count)?;
            rising.push(reading.map_or(0.0, |reading| reading.mbps));
            if reading.is_none() && self.failure == Some(TuneFailure::Connect) {
                break;
            }
            if plan::stop_rising(&rising) {
                break;
            }
        }
        let current = self.provider.connections;
        if current <= usable
            && !self
                .readings
                .iter()
                .any(|reading| reading.port == port && reading.tls == tls && reading.connections == current)
        {
            self.measure(TunePhase::Connections, port, tls, current)?;
        }
        let round = self.on_port(port, tls);
        let initial = plan::averages(&round, |reading| reading.connections);
        let Some(candidate) = plan::fastest_connections(&round) else {
            return Ok(TuneOutcome::failed(TuneFailure::TooSlow));
        };
        let mut repeats: Vec<(i32, f64)> = Vec::new();
        for count in plan::counts_to_repeat(current, candidate, &initial) {
            if let Some(repeat) = self.measure(TunePhase::Connections, port, tls, count)?
                && repeat.connections == count
            {
                repeats.retain(|(known, _)| *known != count);
                repeats.push((count, repeat.mbps));
            }
        }
        let last = self.on_port(port, tls);
        let Some(fastest) = plan::fastest_connections(&last) else {
            return Ok(TuneOutcome::failed(TuneFailure::TooSlow));
        };
        let recommended = plan::recommend(current, fastest, limit, tried, &initial, &repeats);
        let speed = plan::averages(&last, |reading| reading.connections);
        let mbps = plan::speed_of(&speed, recommended)
            .or_else(|| {
                speed
                    .iter()
                    .filter(|(count, _)| *count <= recommended)
                    .max_by_key(|(count, _)| *count)
                    .map(|(_, speed)| *speed)
            })
            .or_else(|| plan::speed_of(&speed, fastest))
            .unwrap_or(0.0);
        Ok(TuneOutcome::Success {
            result: TuneResult {
                limit,
                tried,
                port,
                tls,
                connections: recommended,
                fastest_connections: fastest,
                mbps,
                readings: self.readings.clone(),
                downloaded_bytes: self.downloaded,
            },
        })
    }

    fn on_port(&self, port: i32, tls: bool) -> Vec<TuneReading> {
        self.readings
            .iter()
            .copied()
            .filter(|reading| reading.port == port && reading.tls == tls)
            .collect()
    }

    fn progress(&self, phase: TunePhase, connections: i32, port: i32, tls: bool) {
        (self.on_progress)(TuneProgress {
            phase,
            connections,
            port,
            tls,
            readings: self.readings.clone(),
        });
    }

    /// Gives the server time to free the slots of closed connections.
    fn settle(&self) -> Result<(), Interrupted> {
        self.cancel.sleep(self.tuner.settle)
    }

    /// Opens `count` connections at once; each result keeps its session when it signed in.
    fn open_batch(&self, target: &UsenetProvider, count: i32) -> Result<Vec<OpenResult>, Interrupted> {
        let count = usize::try_from(count).unwrap_or(0);
        let batch = Arc::new(Batch {
            state: Mutex::new(BatchState {
                cancelled: false,
                sockets: (0..count).map(|_| Vec::new()).collect(),
                results: (0..count).map(|_| None).collect(),
            }),
            done: AtomicUsize::new(0),
        });
        // The addresses were resolved once; each batch dials them on its own port, as upstream keeps
        // `InetAddress`es and connects to the target's port.
        let addresses: Vec<SocketAddr> = match u16::try_from(target.port) {
            Ok(port) => self
                .addresses
                .iter()
                .map(|address| SocketAddr::new(address.ip(), port))
                .collect(),
            Err(_) => Vec::new(),
        };
        for i in 0..count {
            let batch_for_thread = batch.clone();
            let tester = self.tuner.tester.clone();
            let target = target.clone();
            let allow_private = self.allow_private;
            let addresses = addresses.clone();
            let cancel = self.cancel.clone();
            let open = move || {
                let batch = batch_for_thread;
                let new_socket = |socket: &TcpStream| -> io::Result<()> {
                    let mut state = lock(&batch.state);
                    if state.cancelled {
                        return Err(io::Error::other("Connection batch cancelled"));
                    }
                    state.sockets[i].push(socket.try_clone()?);
                    Ok(())
                };
                let result = if lock(&batch.state).cancelled {
                    unreachable_result()
                } else {
                    tester.open_with(&target, allow_private, Some(addresses), &new_socket)
                };
                let late = {
                    let mut state = lock(&batch.state);
                    if state.cancelled {
                        result.session
                    } else {
                        state.results[i] = Some(result);
                        None
                    }
                };
                // Signed in after a stop: nobody waits for it, so it signs itself out.
                if let Some(session) = late {
                    sign_out(vec![session]);
                }
                batch.done.fetch_add(1, Ordering::SeqCst);
                cancel.notify();
            };
            if thread::Builder::new()
                .name("usenet-tune-open".into())
                .spawn(open)
                .is_err()
            {
                batch.done.fetch_add(1, Ordering::SeqCst);
            }
        }
        let finished = || batch.done.load(Ordering::SeqCst) >= count;
        if self.cancel.wait(None, true, finished).is_err() {
            // Close the sign-ins still in progress, so the server sees them end at once; the
            // sessions already open are signed out. Unlike upstream, the stop does not wait for
            // the closed ones' threads: on Windows, shutting a socket down does not wake a read
            // blocked on it, which would hold the run until the sign-in timeout.
            let (sockets, open) = {
                let mut state = lock(&batch.state);
                state.cancelled = true;
                let mut open = Vec::new();
                let mut sockets = Vec::new();
                for i in 0..count {
                    match state.results[i].take().and_then(|opened| opened.session) {
                        Some(session) => open.push(session),
                        None => sockets.append(&mut state.sockets[i]),
                    }
                }
                (sockets, open)
            };
            for socket in &sockets {
                let _ = socket.shutdown(std::net::Shutdown::Both);
            }
            sign_out(open);
            return Err(Interrupted);
        }
        let mut state = lock(&batch.state);
        Ok(state
            .results
            .iter_mut()
            .map(|slot| slot.take().unwrap_or_else(unreachable_result))
            .collect())
    }

    /// Downloads with `connections` connections for the step's length after a short warm-up;
    /// `None` (and `failure`) when nothing could be measured. Sign-in time is not measured.
    fn measure(
        &mut self,
        phase: TunePhase,
        port: i32,
        tls: bool,
        connections: i32,
    ) -> Result<Option<TuneReading>, Interrupted> {
        self.failure = None;
        self.progress(phase, connections, port, tls);
        let target = UsenetProvider {
            port,
            tls,
            ..self.provider.clone()
        };
        let sessions: Vec<NntpSession> = self
            .open_batch(&target, connections)?
            .into_iter()
            .filter_map(|opened| opened.session)
            .collect();
        if sessions.is_empty() {
            self.failure = Some(TuneFailure::Connect);
            self.settle()?;
            return Ok(None);
        }
        let opened = sessions.len() as i32;
        let counters = Arc::new(StepCounters::default());
        let mut sockets = Vec::new();
        let mut workers = Vec::new();
        for session in sessions {
            if let Ok(socket) = session.socket_handle() {
                sockets.push(socket);
            }
            counters.alive.fetch_add(1, Ordering::SeqCst);
            let worker_counters = counters.clone();
            let articles = self.articles.clone();
            let next = self.next.clone();
            let pipeline = self.pipeline;
            let cancel = self.cancel.clone();
            let work = move || {
                download(session, &articles, &next, pipeline, &worker_counters);
                worker_counters.alive.fetch_sub(1, Ordering::SeqCst);
                cancel.notify();
            };
            match thread::Builder::new().name("usenet-tune".into()).spawn(work) {
                Ok(worker) => workers.push(worker),
                Err(_) => {
                    counters.alive.fetch_sub(1, Ordering::SeqCst);
                }
            }
        }
        let mut bytes_per_second = 0.0;
        let measured = (|| -> Result<Option<TuneReading>, Interrupted> {
            self.cancel.sleep(self.tuner.warmup)?;
            let start_bytes = counters.received.load(Ordering::SeqCst);
            let start = Instant::now();
            loop {
                self.cancel.sleep(POLL)?;
                let elapsed = start.elapsed();
                if elapsed >= self.tuner.step {
                    break;
                }
                if elapsed >= MIN_STEP
                    && counters.received.load(Ordering::SeqCst) - start_bytes >= MAX_STEP_BYTES
                {
                    break;
                }
                if counters.alive.load(Ordering::SeqCst) == 0 {
                    break;
                }
            }
            let seconds = start.elapsed().as_secs_f64();
            let bytes = counters.received.load(Ordering::SeqCst) - start_bytes;
            bytes_per_second = bytes as f64 / seconds;
            let answered = counters.answered.load(Ordering::SeqCst);
            if answered >= MISSING_SAMPLE && counters.missing.load(Ordering::SeqCst) * 2 > answered {
                self.failure = Some(TuneFailure::MissingArticles);
                return Ok(None);
            }
            if bytes <= 0 {
                self.failure = Some(TuneFailure::TooSlow);
                return Ok(None);
            }
            let reading = TuneReading {
                port,
                tls,
                connections: opened,
                mbps: bytes as f64 * 8.0 / 1e6 / seconds,
            };
            self.readings.push(reading);
            self.progress(phase, connections, port, tls);
            Ok(Some(reading))
        })();
        let stopped = measured.is_err();
        let drain = if stopped {
            plan::MIN_DRAIN_MS
        } else {
            let received = counters.received.load(Ordering::SeqCst);
            let bodies = counters.bodies.load(Ordering::SeqCst).max(1);
            plan::drain_ms(
                opened,
                self.pipeline,
                received as f64 / f64::from(bodies),
                bytes_per_second,
            )
        };
        let spent = self.finish(workers, &sockets, &counters, Duration::from_millis(drain));
        self.downloaded += counters.received.load(Ordering::SeqCst);
        let spent = spent?;
        // Signed-out slots are freed while the replies drain, so only the rest of the settle time
        // is left. A connection closed in the middle of a reply gets the whole of it.
        let settle = match spent {
            None => self.tuner.settle,
            Some(spent) => self.tuner.settle.saturating_sub(spent),
        };
        self.cancel.sleep(settle)?;
        measured
    }

    /// Ends a step: each worker sends QUIT after its next reply and reads the replies still due up
    /// to the goodbye, within `drain`. Then every session is closed. Returns the time spent when
    /// every worker was done in time, or `None` when some were closed in the middle of a reply.
    fn finish(
        &self,
        workers: Vec<JoinHandle<()>>,
        sockets: &[TcpStream],
        counters: &StepCounters,
        drain: Duration,
    ) -> Result<Option<Duration>, Interrupted> {
        counters.ending.store(true, Ordering::SeqCst);
        let start = Instant::now();
        let all_done = || counters.alive.load(Ordering::SeqCst) == 0;
        // Stopped while draining: close at once.
        let interrupted = self.cancel.wait(Some(start + drain), true, all_done).is_err();
        let done = all_done();
        for socket in sockets {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        for worker in workers {
            let _ = self
                .cancel
                .wait(Some(Instant::now() + Duration::from_millis(1_000)), false, || {
                    worker.is_finished()
                });
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
        if interrupted {
            return Err(Interrupted);
        }
        Ok(done.then(|| start.elapsed()))
    }
}

/// BODY requests, `pipeline` in flight. Once `ending` is set: QUIT after the next reply, then the
/// replies still due up to the goodbye. Until then, or until the session is closed.
fn download(
    mut session: NntpSession,
    articles: &[String],
    next: &AtomicI32,
    pipeline: i32,
    counters: &StepCounters,
) {
    let next_id = || {
        let index = next.fetch_add(1, Ordering::SeqCst);
        &articles[index.rem_euclid(articles.len() as i32) as usize]
    };
    let _ = (|| -> io::Result<()> {
        session.set_timeout(READ_TIMEOUT);
        let first: Vec<String> = (0..pipeline).map(|_| format!("BODY <{}>", next_id())).collect();
        session.commands(&first)?;
        let mut quitting = false;
        loop {
            let Some(status) = session.read_line()? else {
                return Ok(());
            };
            counters.answered.fetch_add(1, Ordering::SeqCst);
            let code: String = status.chars().take(3).collect();
            match code.as_str() {
                "222" => {
                    session.skip_body(&mut |read| {
                        counters.received.fetch_add(read as i64, Ordering::SeqCst);
                    })?;
                    counters.bodies.fetch_add(1, Ordering::SeqCst);
                }
                "430" | "423" => {
                    counters.missing.fetch_add(1, Ordering::SeqCst);
                }
                // The goodbye after QUIT, or an error.
                _ => return Ok(()),
            }
            if quitting {
                continue;
            }
            if counters.ending.load(Ordering::SeqCst) {
                quitting = true;
                session.command("QUIT")?;
            } else {
                session.command(&format!("BODY <{}>", next_id()))?;
            }
        }
    })();
    // Closed at the end of the step, or the connection failed: either way this worker is done.
    session.shutdown();
}

/// Signs idle sessions out and waits briefly for each goodbye before closing. Some servers keep
/// counting a connection closed without QUIT for minutes, and a rerun would hit it.
fn sign_out(mut sessions: Vec<NntpSession>) {
    for session in &mut sessions {
        let _ = session.command("QUIT");
    }
    let deadline = Instant::now() + SIGN_OUT;
    for mut session in sessions {
        // Whole milliseconds, as upstream's `soTimeout`.
        let left =
            Duration::from_millis(deadline.saturating_duration_since(Instant::now()).as_millis() as u64);
        if !left.is_zero() {
            session.set_timeout(left);
            let _ = session.read_line();
        }
        session.shutdown();
    }
}

/// `downloadTestArticles`: the message ids of upstream's test NZB.
pub fn download_test_articles() -> io::Result<Vec<String>> {
    download_articles_from(TEST_NZB_URL)
}

/// The message ids of the NZB at `url`, read up to 4 MiB, with Nuvio's User-Agent. Connects
/// within 15 s and waits up to 30 s for each read, as upstream's OkHttp client; never through a
/// proxy (RUS-01): upstream's client, without a proxy selector set by the app, goes direct. No
/// error names the URL.
pub fn download_articles_from(url: &str) -> io::Result<Vec<String>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| io::Error::other("Test NZB: no HTTP client"))?;
        let mut response = client
            .get(url)
            .header(USER_AGENT, nuvio_user_agent())
            .send()
            .await
            .map_err(|_| io::Error::other("Test NZB: request failed"))?;
        if !response.status().is_success() {
            return Err(io::Error::other(format!(
                "Test NZB: HTTP {}",
                response.status().as_u16()
            )));
        }
        let mut body = Vec::new();
        while body.len() <= MAX_NZB_BYTES {
            match response
                .chunk()
                .await
                .map_err(|_| io::Error::other("Test NZB: read failed"))?
            {
                Some(chunk) => body.extend_from_slice(&chunk),
                None => break,
            }
        }
        if body.len() > MAX_NZB_BYTES {
            return Err(io::Error::other("Test NZB too large"));
        }
        Ok(plan::message_ids(&String::from_utf8_lossy(&body)))
    })
}

#[cfg(test)]
mod tests {
    // `NntpProviderTunerTest.kt`, NuvioTV's tests of the same tuner. Only loopback servers: no
    // real provider and no real URL is ever reached.
    use super::plan::*;
    use super::*;
    use crate::usenet::nntp::tester::NntpStream;
    use rand::SeedableRng;
    use rand::seq::SliceRandom;
    use std::collections::HashSet;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn reading(connections: i32, mbps: f64) -> TuneReading {
        reading_on(563, connections, mbps)
    }

    fn reading_on(port: i32, connections: i32, mbps: f64) -> TuneReading {
        TuneReading {
            port,
            tls: true,
            connections,
            mbps,
        }
    }

    fn provider_on(port: i32, tls: bool) -> UsenetProvider {
        UsenetProvider {
            port,
            tls,
            ..Default::default()
        }
    }

    #[test]
    fn the_usable_share_stays_under_the_limit() {
        assert_eq!(usable(Some(53), 54), 48);
        assert_eq!(usable(Some(100), 101), 90);
        assert_eq!(usable(Some(1), 2), 1);
        assert_eq!(usable(Some(5), 6), 4);
        assert_eq!(usable(None, 100), 100);
    }

    #[test]
    fn the_probe_is_capped() {
        assert_eq!(probe_cap(20), 100);
        assert_eq!(probe_cap(150), 150);
        assert_eq!(probe_cap(4096), 200);
    }

    #[test]
    fn the_ladder_ends_at_the_usable_count() {
        assert_eq!(ladder(48), vec![4, 8, 12, 16, 24, 32, 48]);
        assert_eq!(ladder(10), vec![4, 8, 10]);
        assert_eq!(ladder(3), vec![3]);
    }

    #[test]
    fn tls_ports_stay_tls() {
        assert_eq!(ports(&provider_on(563, true)), vec![(563, true), (443, true)]);
        assert_eq!(
            ports(&provider_on(5563, true)),
            vec![(5563, true), (563, true), (443, true)]
        );
        assert_eq!(ports(&provider_on(119, false)), vec![(119, false)]);
    }

    #[test]
    fn the_fewest_connections_near_the_best_speed() {
        let readings = [
            reading(8, 100.0),
            reading(16, 190.0),
            reading(24, 195.0),
            reading(32, 198.0),
        ];
        assert_eq!(fastest_connections(&readings), Some(16));
        assert_eq!(
            fastest_connections(&[reading(8, 195.0), reading(16, 202.0)]),
            Some(8)
        );
        assert_eq!(
            fastest_connections(&[reading(8, 150.0), reading(16, 200.0), reading(24, 205.0)]),
            Some(16)
        );
        assert_eq!(fastest_connections(&[]), None);
    }

    #[test]
    fn the_recommendation_stays_under_the_limit_and_is_raised_only_when_clearly_faster() {
        let initial = [(10, 100.0), (32, 130.0)];
        let repeat = [(10, 101.0), (32, 129.0)];
        assert_eq!(recommend(100, 16, Some(53), 54, &[], &[]), 48);
        assert_eq!(recommend(30, 16, Some(53), 54, &initial, &repeat), 30);
        assert_eq!(recommend(300, 16, None, 200, &initial, &repeat), 300);
        assert_eq!(recommend(10, 32, Some(53), 54, &initial, &repeat), 32);
        assert_eq!(
            recommend(10, 32, Some(53), 54, &initial, &[(10, 120.0), (32, 125.0)]),
            10
        );
        assert_eq!(recommend(10, 32, Some(53), 54, &initial, &[]), 10);
        assert_eq!(recommend(10, 32, Some(53), 54, &[(32, 130.0)], &repeat), 10);
    }

    #[test]
    fn only_a_possible_raise_is_measured_again() {
        assert_eq!(counts_to_repeat(8, 16, &[(8, 100.0), (16, 130.0)]), vec![8, 16]);
        assert_eq!(
            counts_to_repeat(50, 12, &[(12, 100.0), (16, 98.0), (50, 99.0)]),
            Vec::<i32>::new()
        );
        assert_eq!(
            counts_to_repeat(55, 54, &[(48, 668.0), (54, 703.0)]),
            Vec::<i32>::new()
        );
        assert_eq!(counts_to_repeat(8, 16, &[(16, 130.0)]), Vec::<i32>::new());
    }

    #[test]
    fn skipping_the_repeats_never_changes_the_recommendation() {
        // Where nothing is repeated now, the two best counts measured again (as before) with any
        // speeds lead to the same recommendation as no repeat at all.
        let mut random = rand::rngs::StdRng::seed_from_u64(7);
        let counts = [4, 8, 12, 16, 24, 32, 48, 54];
        let mut checked = 0;
        for _ in 0..20_000 {
            let limit = if random.gen_bool(0.5) {
                None
            } else {
                Some(random.gen_range(5..70))
            };
            let tried = limit.map_or_else(|| random.gen_range(5..70), |limit| limit + 1);
            let current = random.gen_range(1..70);
            let mut shuffled = counts.to_vec();
            shuffled.shuffle(&mut random);
            let take = random.gen_range(1..counts.len() + 1);
            let mut measured: Vec<i32> = shuffled.into_iter().take(take).collect();
            if random.gen_bool(0.5) {
                measured.push(current);
            }
            let mut seen = HashSet::new();
            measured.retain(|count| seen.insert(*count));
            // Coarse speeds, so ties and near ties happen.
            let round: Vec<TuneReading> = measured
                .iter()
                .map(|&count| reading(count, f64::from(random.gen_range(1..20)) * 10.0))
                .collect();
            let initial = averages(&round, |reading| reading.connections);
            let candidate = fastest_connections(&round).unwrap();
            if !counts_to_repeat(current, candidate, &initial).is_empty() {
                continue;
            }
            let mut best = initial.clone();
            best.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
            let repeated: Vec<TuneReading> = best
                .iter()
                .take(2)
                .map(|(count, _)| reading(*count, f64::from(random.gen_range(1..20)) * 10.0))
                .collect();
            let all: Vec<TuneReading> = round.iter().chain(&repeated).copied().collect();
            let repeats: Vec<(i32, f64)> = repeated.iter().map(|r| (r.connections, r.mbps)).collect();
            let with_repeats = recommend(
                current,
                fastest_connections(&all).unwrap(),
                limit,
                tried,
                &initial,
                &repeats,
            );
            assert_eq!(
                recommend(current, candidate, limit, tried, &initial, &[]),
                with_repeats
            );
            checked += 1;
        }
        assert!(checked > 5_000);
    }

    fn pick(readings: &[TuneReading], current: (i32, bool)) -> Option<(i32, bool)> {
        pick_port(readings, current, |_, _| -> Result<Option<TuneReading>, ()> {
            panic!("Equal counts should need no recheck")
        })
        .unwrap()
    }

    #[test]
    fn the_current_port_stays_unless_another_is_clearly_faster() {
        let current = (563, true);
        assert_eq!(
            pick(&[reading(8, 100.0), reading_on(443, 8, 108.0)], current),
            Some(current)
        );
        assert_eq!(
            pick(&[reading(8, 100.0), reading_on(443, 8, 130.0)], current),
            Some((443, true))
        );
        assert_eq!(pick(&[reading_on(443, 8, 130.0)], current), Some((443, true)));
        assert_eq!(pick(&[], current), None);
    }

    #[test]
    fn partially_opened_port_samples_are_compared_at_a_common_count() {
        let current = (563, true);
        let partial = [reading(3, 100.0), reading_on(443, 8, 180.0)];
        let picked = pick_port(&partial, current, |old, count| -> Result<_, ()> {
            assert_eq!(old.port, 443);
            assert_eq!(count, 3);
            Ok(Some(TuneReading {
                connections: count,
                mbps: 105.0,
                ..*old
            }))
        });
        assert_eq!(picked, Ok(Some(current)));
        let picked = pick_port(&partial, current, |old, count| -> Result<_, ()> {
            Ok(Some(TuneReading {
                connections: count,
                mbps: 120.0,
                ..*old
            }))
        });
        assert_eq!(picked, Ok(Some((443, true))));
        let alternate = [reading(8, 100.0), reading_on(443, 3, 140.0)];
        assert_eq!(
            pick_port(&alternate, current, |_, _| -> Result<_, ()> { Ok(None) }),
            Ok(Some(current))
        );
        let picked = pick_port(&alternate, current, |old, _| -> Result<_, ()> {
            Ok(Some(TuneReading {
                connections: 2,
                ..*old
            }))
        });
        assert_eq!(picked, Ok(Some(current)));
    }

    #[test]
    fn a_rising_round_stops_after_two_steps_without_gain() {
        assert!(!stop_rising(&[50.0, 100.0]));
        assert!(!stop_rising(&[50.0, 100.0, 150.0, 151.0]));
        assert!(stop_rising(&[50.0, 100.0, 150.0, 151.0, 149.0]));
        assert!(stop_rising(&[100.0, 0.0, 0.0]));
    }

    #[test]
    fn message_ids_are_read_from_segments() {
        let nzb = r#"<file subject="x"><segments>
            <segment bytes="739666" number="1">abc-1@nyuu</segment>
            <segment number="2" bytes="10"> <def@host> </segment></segments></file>"#;
        assert_eq!(message_ids(nzb), vec!["abc-1@nyuu", "def@host"]);
    }

    #[test]
    fn a_finished_step_waits_for_the_bodies_still_due_within_bounds() {
        // 16 connections, 4 bodies of 0.7 MB each, at 20 MB/s: 2.24 s expected, waited up to twice that.
        assert_eq!(drain_ms(16, 4, 700_000.0, 20_000_000.0), 4480);
        assert_eq!(drain_ms(4, 4, 700_000.0, 20_000_000.0), MIN_DRAIN_MS);
        assert_eq!(drain_ms(48, 4, 700_000.0, 1_000_000.0), MAX_DRAIN_MS);
        assert_eq!(drain_ms(8, 4, 0.0, 20_000_000.0), MIN_DRAIN_MS);
        assert_eq!(drain_ms(8, 4, 700_000.0, 0.0), MIN_DRAIN_MS);
    }

    fn session_reading(wire: &'static [u8]) -> NntpSession {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.write_all(wire);
            thread::sleep(Duration::from_millis(500));
        });
        NntpSession::new(NntpStream::Plain(
            TcpStream::connect(("127.0.0.1", port)).unwrap(),
        ))
    }

    #[test]
    fn a_body_is_read_to_its_end_without_consuming_the_next_reply() {
        let mut session = session_reading(b"line one\r\n..dot stuffed\r\n.\r\n222 next\r\nx\r\n.\r\n");
        assert_eq!(session.skip_body(&mut |_| {}).unwrap(), 28);
        assert_eq!(session.read_line().unwrap().as_deref(), Some("222 next"));
        assert_eq!(session.skip_body(&mut |_| {}).unwrap(), 6);
    }

    #[test]
    fn an_empty_body_ends_at_once() {
        let mut session = session_reading(b".\r\n205 bye\r\n");
        assert_eq!(session.skip_body(&mut |_| {}).unwrap(), 3);
        assert_eq!(session.read_line().unwrap().as_deref(), Some("205 bye"));
    }

    /// Accepts `limit` signed-in connections at a time and serves an article for every BODY; the
    /// rest are refused. `echo` answers the sign-in with the username in lower case, as some
    /// servers do.
    struct FakeProvider {
        port: u16,
        open: Arc<AtomicI32>,
        most: Arc<AtomicI32>,
        refused: Arc<AtomicI32>,
        /// Signed-in connections that ended without QUIT: some providers keep counting those for minutes.
        abandoned: Arc<AtomicI32>,
        closed: Arc<AtomicBool>,
    }

    impl FakeProvider {
        fn new(limit: i32) -> Self {
            Self::with(limit, false, HashSet::new(), false)
        }

        fn with(limit: i32, missing: bool, drop_greetings: HashSet<i32>, echo: bool) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = Self {
                port,
                open: Arc::default(),
                most: Arc::default(),
                refused: Arc::default(),
                abandoned: Arc::default(),
                closed: Arc::default(),
            };
            let attempts = Arc::new(AtomicI32::new(0));
            let slots = Arc::new(Mutex::new(()));
            let mut article = Vec::new();
            for i in 0..2000 {
                article.extend_from_slice(
                    format!("=ybody line {i} with some padding to make it longer\r\n").as_bytes(),
                );
            }
            article.extend_from_slice(b"..starts with a dot\r\n.\r\n");
            let article = Arc::new(article);
            let (open, most, refused, abandoned, closed) = (
                server.open.clone(),
                server.most.clone(),
                server.refused.clone(),
                server.abandoned.clone(),
                server.closed.clone(),
            );
            let drop_greetings = Arc::new(drop_greetings);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    if closed.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let (open, most, refused, abandoned) =
                        (open.clone(), most.clone(), refused.clone(), abandoned.clone());
                    let (attempts, slots, article, drop_greetings) = (
                        attempts.clone(),
                        slots.clone(),
                        article.clone(),
                        drop_greetings.clone(),
                    );
                    thread::spawn(move || {
                        if drop_greetings.contains(&(attempts.fetch_add(1, Ordering::SeqCst) + 1)) {
                            return;
                        }
                        let counted = {
                            let _slot = lock(&slots);
                            if open.load(Ordering::SeqCst) >= limit {
                                false
                            } else {
                                let now = open.fetch_add(1, Ordering::SeqCst) + 1;
                                most.fetch_max(now, Ordering::SeqCst);
                                true
                            }
                        };
                        let mut output = stream.try_clone().unwrap();
                        let mut input = BufReader::new(stream);
                        let mut quit = false;
                        let mut signed_in = false;
                        let mut user = String::new();
                        let _ = (|| -> io::Result<()> {
                            if !counted {
                                refused.fetch_add(1, Ordering::SeqCst);
                                output.write_all(b"502 too many connections\r\n")?;
                                return Ok(());
                            }
                            output.write_all(b"200 welcome\r\n")?;
                            let mut line = String::new();
                            loop {
                                line.clear();
                                if input.read_line(&mut line)? == 0 {
                                    break;
                                }
                                let line = line.trim_end();
                                if let Some(name) = line.strip_prefix("AUTHINFO USER ") {
                                    user = name.to_owned();
                                    output.write_all(b"381 more\r\n")?;
                                } else if line.starts_with("AUTHINFO PASS") {
                                    signed_in = true;
                                    if echo {
                                        output.write_all(
                                            format!("281 welcome {}\r\n", user.to_lowercase()).as_bytes(),
                                        )?;
                                    } else {
                                        output.write_all(b"281 ok\r\n")?;
                                    }
                                } else if line.starts_with("BODY") {
                                    if missing {
                                        output.write_all(b"430 no such article\r\n")?;
                                    } else {
                                        output.write_all(b"222 0 body\r\n")?;
                                        output.write_all(&article)?;
                                    }
                                } else if line == "QUIT" {
                                    quit = true;
                                    output.write_all(b"205 bye\r\n")?;
                                    break;
                                } else {
                                    output.write_all(b"500 what\r\n")?;
                                }
                            }
                            Ok(())
                        })();
                        if counted {
                            open.fetch_sub(1, Ordering::SeqCst);
                        }
                        if signed_in && !quit {
                            abandoned.fetch_add(1, Ordering::SeqCst);
                        }
                    });
                }
            });
            server
        }
    }

    impl Drop for FakeProvider {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::SeqCst);
            // Wakes the accept loop so it sees the flag.
            let _ = TcpStream::connect(("127.0.0.1", self.port));
        }
    }

    fn provider(port: u16, connections: i32) -> UsenetProvider {
        UsenetProvider {
            name: "Test".into(),
            host: "127.0.0.1".into(),
            port: i32::from(port),
            tls: false,
            username: "user".into(),
            password: "pass".into(),
            connections,
            ..Default::default()
        }
    }

    fn tuner_with(articles: Vec<String>) -> NntpProviderTuner {
        NntpProviderTuner::with(
            NntpProviderTester::default(),
            Arc::new(move || Ok(articles.clone())),
            Duration::from_millis(400),
            Duration::from_millis(50),
            Duration::from_millis(100),
        )
    }

    fn tuner() -> NntpProviderTuner {
        tuner_with((0..100).map(|i| format!("a{i}@test")).collect())
    }

    fn run(tuner: &NntpProviderTuner, provider: &UsenetProvider, pipeline: i32) -> TuneOutcome {
        tuner
            .tune(provider, true, pipeline, &TuneCancel::new(), &|_| {})
            .unwrap()
    }

    fn success(outcome: TuneOutcome) -> TuneResult {
        match outcome {
            TuneOutcome::Success { result } => result,
            other => panic!("not a success: {other:?}"),
        }
    }

    #[test]
    fn finds_the_limit_and_recommends_staying_under_it() {
        let server = FakeProvider::new(13);
        let phases = Mutex::new(Vec::new());
        let outcome = tuner()
            .tune(
                &provider(server.port, 40),
                true,
                2,
                &TuneCancel::new(),
                &|progress| {
                    let mut phases = lock(&phases);
                    if !phases.contains(&progress.phase) {
                        phases.push(progress.phase);
                    }
                },
            )
            .unwrap();
        let result = success(outcome);
        assert_eq!(result.limit, Some(13));
        assert_eq!(result.tried, 14);
        // 13 less a tenth: 12. The allowance of 40 was over the limit, so it comes down.
        assert_eq!(result.connections, 12);
        assert_eq!(result.port, i32::from(server.port));
        assert!(!result.tls);
        assert!(result.mbps > 0.0);
        assert!(result.downloaded_bytes > 0);
        // Never more than the limit opened at once while measuring, including a single confirmation after the batch refusal.
        assert!(server.most.load(Ordering::SeqCst) <= 13);
        assert_eq!(server.refused.load(Ordering::SeqCst), 4);
        assert!(result.readings.iter().all(|reading| reading.connections <= 12));
        // The port at 8, then 4, 8 and 12. An allowance above the limit can only come down, so nothing is repeated.
        assert_eq!(result.readings.len(), 4);
        assert_eq!(
            *lock(&phases),
            vec![TunePhase::Limit, TunePhase::Port, TunePhase::Connections]
        );
        // Every connection signed out, the measured ones after reading the bodies still due.
        thread::sleep(Duration::from_millis(300));
        assert_eq!(server.abandoned.load(Ordering::SeqCst), 0);
        assert_eq!(server.open.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn stopping_while_measuring_signs_every_connection_out() {
        let server = FakeProvider::new(30);
        let tuner = Arc::new(tuner());
        let cancel = TuneCancel::new();
        let (measuring, measured) = mpsc::channel();
        let measuring = Mutex::new(measuring);
        let worker = {
            let (tuner, cancel, provider) = (tuner.clone(), cancel.clone(), provider(server.port, 20));
            thread::spawn(move || {
                tuner.tune(&provider, true, 4, &cancel, &|progress| {
                    if progress.phase == TunePhase::Connections {
                        let _ = lock(&measuring).send(());
                    }
                })
            })
        };
        measured.recv_timeout(Duration::from_secs(30)).unwrap();
        thread::sleep(Duration::from_millis(200));
        let start = Instant::now();
        cancel.cancel();
        assert_eq!(worker.join().unwrap(), None);
        assert!(start.elapsed() < Duration::from_millis(MIN_DRAIN_MS + 2_000));
        thread::sleep(Duration::from_millis(300));
        assert_eq!(server.abandoned.load(Ordering::SeqCst), 0);
        assert_eq!(server.open.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn without_a_refusal_the_limit_is_unknown_and_the_probe_stops_at_its_cap() {
        let server = FakeProvider::new(1000);
        let result = success(run(&tuner(), &provider(server.port, 6), 1));
        assert_eq!(result.limit, None);
        assert_eq!(result.tried, PROBE_CAP);
        assert!(
            result
                .readings
                .iter()
                .any(|reading| reading.port == i32::from(server.port) && reading.connections == 6)
        );
        assert_eq!(server.refused.load(Ordering::SeqCst), 0);
        // A faster count may raise it; it is never lowered below the current allowance.
        assert!(result.connections >= 6);
    }

    #[test]
    fn two_lost_greetings_leave_the_limit_unknown_and_preserve_the_allowance() {
        let server = FakeProvider::with(40, false, HashSet::from([8, 9]), false);
        let result = success(run(&tuner(), &provider(server.port, 40), 2));
        assert_eq!(result.limit, None);
        assert_eq!(result.tried, 7);
        assert_eq!(result.connections, 40);
        assert_eq!(server.refused.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_test_articles_and_missing_test_data_are_reported() {
        let server = FakeProvider::with(20, true, HashSet::new(), false);
        assert_eq!(
            run(&tuner(), &provider(server.port, 10), 2),
            TuneOutcome::failed(TuneFailure::MissingArticles)
        );
        let server = FakeProvider::new(20);
        assert_eq!(
            run(&tuner_with(Vec::new()), &provider(server.port, 10), 2),
            TuneOutcome::failed(TuneFailure::TestData)
        );
    }

    #[test]
    fn restarting_closes_sockets_stalled_on_the_previous_greeting() {
        let tuner = Arc::new(tuner_with(Vec::new()));
        let stalled = TcpListener::bind("127.0.0.1:0").unwrap();
        let stalled_port = stalled.local_addr().unwrap().port();
        let cancel = TuneCancel::new();
        let old = {
            let (tuner, cancel) = (tuner.clone(), cancel.clone());
            thread::spawn(move || tuner.tune(&provider(stalled_port, 8), true, 1, &cancel, &|_| {}))
        };
        let mut sockets = Vec::new();
        for _ in 0..PROBE_BATCH {
            let (socket, _) = stalled.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_millis(1_000)))
                .unwrap();
            sockets.push(socket);
        }
        cancel.cancel();
        let server = FakeProvider::new(2);
        let closed = Mutex::new(None);
        let restarted = tuner
            .tune(
                &provider(server.port, 2),
                true,
                1,
                &TuneCancel::new(),
                &|progress| {
                    if progress.phase == TunePhase::Limit && progress.connections == 0 {
                        let all_closed = sockets.iter().all(|socket| {
                            let mut byte = [0u8; 1];
                            matches!((&*socket).read(&mut byte), Ok(0))
                        });
                        lock(&closed).get_or_insert(all_closed);
                    }
                },
            )
            .unwrap();
        assert_eq!(restarted, TuneOutcome::failed(TuneFailure::TestData));
        assert_eq!(*lock(&closed), Some(true));
        assert_eq!(old.join().unwrap(), None);
    }

    #[test]
    fn a_refused_first_connection_is_a_setup_failure() {
        let server = FakeProvider::new(0);
        assert_eq!(
            run(&tuner(), &provider(server.port, 10), 2),
            TuneOutcome::Failed {
                reason: TuneFailure::Connect,
                connect: Some(UsenetProviderTestResult::Refused),
            }
        );
        let blocked = tuner().tune(&provider(1, 10), false, 2, &TuneCancel::new(), &|_| {});
        assert_eq!(
            blocked,
            Some(TuneOutcome::Failed {
                reason: TuneFailure::Connect,
                connect: Some(UsenetProviderTestResult::PrivateNetwork),
            })
        );
    }

    #[test]
    fn neither_credential_reaches_the_progress_or_the_result() {
        // The server echoes the username in lower case in its 281 reply.
        let server = FakeProvider::with(6, false, HashSet::new(), true);
        let target = UsenetProvider {
            username: "SecretName".into(),
            password: "Pa55Word".into(),
            ..provider(server.port, 4)
        };
        let shown = Mutex::new(Vec::new());
        let outcome = tuner()
            .tune(&target, true, 1, &TuneCancel::new(), &|progress| {
                lock(&shown).push(serde_json::to_string(&progress).unwrap());
            })
            .unwrap();
        let mut all = lock(&shown).join("\n");
        all.push_str(&serde_json::to_string(&outcome).unwrap());
        let all = all.to_lowercase();
        assert!(matches!(outcome, TuneOutcome::Success { .. }));
        assert!(!all.contains("secretname"));
        assert!(!all.contains("pa55word"));
        assert!(!all.contains("127.0.0.1"));
    }

    /// A one-shot HTTP server on loopback: answers `status` with `body` and sends back the request.
    fn http_server(status: &'static str, body: Vec<u8>) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://127.0.0.1:{}/test.nzb",
            listener.local_addr().unwrap().port()
        );
        let (sent, request) = mpsc::channel();
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let _ = sent.send(head);
            let mut stream = stream;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = stream.write_all(&body);
        });
        (url, request)
    }

    #[test]
    fn the_test_nzb_is_read_with_nuvios_user_agent_and_a_size_cap() {
        let nzb = br#"<nzb><file><segments><segment number="1">a1@test</segment><segment number="2">a2@test</segment></segments></file></nzb>"#;
        let (url, request) = http_server("200 OK", nzb.to_vec());
        assert_eq!(download_articles_from(&url).unwrap(), vec!["a1@test", "a2@test"]);
        let head = request.recv().unwrap().to_lowercase();
        let agent = format!("user-agent: {}", nuvio_user_agent().to_lowercase());
        assert!(head.contains(&agent), "{head}");
        assert!(nuvio_user_agent().starts_with("NuvioDesktop/"));

        let (url, _) = http_server("404 Not Found", Vec::new());
        assert!(download_articles_from(&url).is_err());
        let (url, _) = http_server("200 OK", vec![b'x'; MAX_NZB_BYTES + 1]);
        assert!(download_articles_from(&url).is_err());
    }

    #[test]
    fn the_test_nzb_url_is_upstreams_constant() {
        // Upstream's `TEST_NZB_URL`, the one real service URL of the Usenet port (2026-12-19).
        assert!(TEST_NZB_URL.starts_with("https://"));
        assert!(TEST_NZB_URL.ends_with("/tests/test_download_1GB.nzb"));
    }
}
