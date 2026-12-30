//! Display sleep inhibition while video plays.
//!
//! Windows: `SetThreadExecutionState` is per thread, so — like `player_bridge.cpp` — a dedicated
//! thread holds `ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED` until released.
//! macOS: `/usr/bin/caffeinate -d -i -w <pid>` (same as NuvioDesktop).
//! Linux: Desktop idle inhibitors over the session bus (org.freedesktop.ScreenSaver and
//! org.gnome.SessionManager, held together) complemented by `systemd-inhibit --what=idle:sleep`.
//! Unsupported platforms remain a no-op.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

struct Inhibitor {
    stop: Sender<()>,
    thread: JoinHandle<()>,
}

static INHIBITOR: Mutex<Option<Inhibitor>> = Mutex::new(None);

// The isolated bus smoke test (`linux_smoke.rs`) must wait for the cookie to reach the worker,
// not merely for the mock service to have written its reply.
#[cfg(all(test, target_os = "linux"))]
pub(super) static LINUX_GRANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Enables or disables display/system sleep inhibition. Idempotent; returns `true` on success.
pub fn set_display_sleep_inhibited(inhibited: bool) -> bool {
    let mut slot = INHIBITOR.lock().unwrap_or_else(PoisonError::into_inner);
    if inhibited {
        if slot.is_some() {
            return true;
        }
        let (stop, wait) = mpsc::channel::<()>();
        let spawned = std::thread::Builder::new()
            .name("nuvio-display-sleep-inhibit".into())
            .spawn(move || {
                os::inhibit();
                // Blocks until released (message or sender dropped).
                let _ = wait.recv();
                os::release();
            });
        match spawned {
            Ok(thread) => {
                *slot = Some(Inhibitor { stop, thread });
                true
            }
            Err(error) => {
                log::warn!("failed to start display sleep inhibitor: {error}");
                false
            }
        }
    } else {
        if let Some(inhibitor) = slot.take() {
            let _ = inhibitor.stop.send(());
            let _ = inhibitor.thread.join();
        }
        true
    }
}

/// Whether display sleep is currently inhibited by this process.
pub fn is_display_sleep_inhibited() -> bool {
    INHIBITOR.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

#[cfg(windows)]
mod os {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    pub fn inhibit() {
        // SAFETY: plain Win32 call affecting only the calling (dedicated) thread.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }

    pub fn release() {
        // SAFETY: plain Win32 call affecting only the calling (dedicated) thread.
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;

    static CAFFEINATE: Mutex<Option<Child>> = Mutex::new(None);

    pub fn inhibit() {
        let mut slot = CAFFEINATE.lock().unwrap_or_else(|e| e.into_inner());
        if slot
            .as_mut()
            .is_some_and(|child| child.try_wait().ok().flatten().is_none())
        {
            return;
        }
        match Command::new("/usr/bin/caffeinate")
            .args(["-d", "-i", "-w", &std::process::id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => *slot = Some(child),
            Err(error) => log::warn!("could not start caffeinate: {error}"),
        }
    }

    pub fn release() {
        let mut slot = CAFFEINATE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(mut child) = slot.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::process::{Child, Command, Stdio};
    use std::sync::Mutex;

    static STATE: Mutex<Option<LinuxInhibitors>> = Mutex::new(None);

    struct LinuxInhibitors {
        idle: Vec<IdleInhibitor>,
        systemd: Option<Child>,
    }

    struct IdleInhibitor {
        connection: zbus::blocking::Connection,
        service: &'static str,
        path: &'static str,
        cookie: u32,
    }

    impl IdleInhibitor {
        fn acquire(service: &'static str, path: &'static str, gnome: bool) -> Option<Self> {
            let connection = zbus::blocking::connection::Builder::session()
                .and_then(|builder| {
                    builder
                        .method_timeout(std::time::Duration::from_millis(3000))
                        .build()
                })
                .inspect_err(|error| log::warn!("could not connect to session bus for {service}: {error}"))
                .ok()?;
            let cookie: u32 = if gnome {
                let reply = connection
                    .call_method(
                        Some(service),
                        path,
                        Some(service),
                        "Inhibit",
                        &("Nuvio", 0u32, "Media playback", 12u32),
                    )
                    .inspect_err(|error| log::warn!("could not inhibit {service}: {error}"))
                    .ok()?;
                reply.body().deserialize::<u32>().ok()?
            } else {
                let reply = connection
                    .call_method(
                        Some(service),
                        path,
                        Some(service),
                        "Inhibit",
                        &("Nuvio", "Media playback"),
                    )
                    .inspect_err(|error| log::warn!("could not inhibit {service}: {error}"))
                    .ok()?;
                reply.body().deserialize::<u32>().ok()?
            };
            Some(Self {
                connection,
                service,
                path,
                cookie,
            })
        }

        fn release(self) {
            // D-Bus member names are case-sensitive: `UnInhibit` on org.freedesktop.ScreenSaver
            // (upstream `@DBusMemberName("UnInhibit")`), `Uninhibit` on GNOME's SessionManager.
            let method = if self.service == "org.gnome.SessionManager" {
                "Uninhibit"
            } else {
                "UnInhibit"
            };
            let _ = self.connection.call_method(
                Some(self.service),
                self.path,
                Some(self.service),
                method,
                &(self.cookie,),
            );
        }
    }

    fn start_systemd_inhibit() -> Option<Child> {
        Command::new("systemd-inhibit")
            .args([
                "--what=idle:sleep",
                "--who=Nuvio",
                "--why=Media playback",
                "--mode=block",
                "cat",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .inspect_err(|error| log::warn!("could not start systemd-inhibit: {error}"))
            .ok()
    }

    pub fn inhibit() {
        let mut slot = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return;
        }
        let idle: Vec<IdleInhibitor> = [
            (
                "org.freedesktop.ScreenSaver",
                "/org/freedesktop/ScreenSaver",
                false,
            ),
            ("org.gnome.SessionManager", "/org/gnome/SessionManager", true),
        ]
        .into_iter()
        .filter_map(|(service, path, gnome)| IdleInhibitor::acquire(service, path, gnome))
        .collect();
        if idle.is_empty() {
            log::warn!("no desktop idle inhibitor is available; systemd-inhibit still applies");
        }
        #[cfg(test)]
        super::LINUX_GRANTED.store(!idle.is_empty(), std::sync::atomic::Ordering::Release);
        *slot = Some(LinuxInhibitors {
            idle,
            systemd: start_systemd_inhibit(),
        });
    }

    pub fn release() {
        let mut slot = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = slot.take() else { return };
        #[cfg(test)]
        super::LINUX_GRANTED.store(false, std::sync::atomic::Ordering::Release);
        for inhibitor in state.idle {
            inhibitor.release();
        }
        if let Some(mut child) = state.systemd {
            drop(child.stdin.take());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while std::time::Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod os {
    pub fn inhibit() {}
    pub fn release() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inhibition_is_idempotent_and_releasable() {
        assert!(set_display_sleep_inhibited(true));
        assert!(set_display_sleep_inhibited(true));
        assert!(is_display_sleep_inhibited());
        assert!(set_display_sleep_inhibited(false));
        assert!(set_display_sleep_inhibited(false));
        assert!(!is_display_sleep_inhibited());
    }
}
