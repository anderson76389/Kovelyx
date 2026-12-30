//! One app at a time for a data folder (`tauri_plugin_single_instance` in the release): a second start
//! hands its link over, brings the first window forward and ends. A file or address that plays in the
//! standalone player has nothing to do with the profiles, so it is not held back.
use std::path::Path;

/// Where a link or a plain second start arrives: `None` only wants the window.
type Woken = Box<dyn Fn(Option<String>) + Send>;

/// A name of its own for each data folder, as another one is another app.
fn name(root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let folder = root.to_string_lossy().to_lowercase();
    let digest = Sha256::digest(folder.as_bytes());
    let id: String = digest.iter().take(8).map(|byte| format!("{byte:02x}")).collect();
    format!("NuvioGpui-{id}")
}

/// Whether this start goes on. Call it on the thread that runs the app, before that. `woken` runs
/// for every later start.
pub(crate) fn claim(root: &Path, link: Option<&str>, woken: Woken) -> bool {
    imp::claim(&name(root), root, link, woken)
}

/// The app is closing: a start from here on opens it again instead of talking to this one.
pub(crate) fn release() {
    imp::release();
}

#[cfg(windows)]
pub(crate) use imp::{Tray, hide, show};

#[cfg(windows)]
mod imp {
    use super::Woken;
    use std::{
        cell::RefCell,
        path::Path,
        time::{Duration, Instant},
    };
    use windows::{
        Win32::{
            Foundation::{
                ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
            },
            System::{
                DataExchange::COPYDATASTRUCT, LibraryLoader::GetModuleHandleW, Threading::CreateMutexW,
            },
            UI::{
                Shell::{
                    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
                },
                WindowsAndMessaging::{
                    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
                    DestroyMenu, DestroyWindow, FindWindowW, GetCursorPos, GetWindowThreadProcessId, HICON,
                    IDI_APPLICATION, IMAGE_ICON, IsIconic, IsWindowVisible, LR_DEFAULTSIZE, LR_SHARED,
                    LoadIconW, LoadImageW, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassExW,
                    RegisterWindowMessageW, SMTO_ABORTIFHUNG, SW_HIDE, SW_RESTORE, SW_SHOW,
                    SendMessageTimeoutW, SetForegroundWindow, ShowWindow, TPM_BOTTOMALIGN, TPM_RETURNCMD,
                    TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE, WM_APP, WM_COPYDATA, WM_LBUTTONDBLCLK,
                    WM_NULL, WM_RBUTTONUP, WNDCLASSEXW, WS_POPUP,
                },
            },
        },
        core::{HSTRING, PCWSTR, w},
    };

    const LINK: usize = 0x4E55;
    const TRAY: u32 = WM_APP + 1;
    const OPEN: usize = 1;
    const QUIT: usize = 2;

    struct Shell {
        /// Never shown. Later starts and the tray talk to it.
        window: HWND,
        woken: Woken,
        tray: Option<Shown>,
        /// Explorer started again and has forgotten every icon.
        taskbar_created: u32,
        /// Kept until the app closes.
        mutex: HANDLE,
    }
    struct Shown {
        labels: Tray,
        quit: std::rc::Rc<dyn Fn()>,
    }
    /// What the menu of the icon says.
    #[derive(Clone, PartialEq)]
    pub(crate) struct Tray {
        pub(crate) open: String,
        pub(crate) quit: String,
    }

    thread_local!(static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) });

    fn module() -> HINSTANCE {
        // SAFETY: the module of this program, which stays.
        unsafe { GetModuleHandleW(None) }
            .map(Into::into)
            .unwrap_or_default()
    }

    pub(super) fn claim(name: &str, _: &Path, link: Option<&str>, woken: Woken) -> bool {
        const PATIENCE: Duration = Duration::from_secs(3);
        let name = HSTRING::from(name);
        // SAFETY: names that live across the calls. The handle is kept in `SHELL`.
        let (mutex, taken) = unsafe {
            let mutex = CreateMutexW(None, false, &name);
            (mutex.unwrap_or_default(), GetLastError() == ERROR_ALREADY_EXISTS)
        };
        // One that is starting has no window yet.
        let start = Instant::now();
        while taken && start.elapsed() < PATIENCE {
            // SAFETY: looks a window up by its class.
            if let Ok(first) = unsafe { FindWindowW(&name, PCWSTR::null()) } {
                if tell(first, link.unwrap_or_default()) {
                    return false;
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // SAFETY: a window and its class of this program, on this thread.
        unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(procedure),
                hInstance: module(),
                lpszClassName: PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                &name,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(module()),
                None,
            );
            // Without it the app works, and a second one opens beside it.
            if let Ok(window) = window {
                SHELL.set(Some(Shell {
                    window,
                    woken,
                    tray: None,
                    taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                    mutex,
                }));
            }
        }
        true
    }

    /// Hands the link to the first app and lets it come forward.
    fn tell(first: HWND, link: &str) -> bool {
        let data = COPYDATASTRUCT {
            dwData: LINK,
            cbData: link.len() as u32,
            lpData: link.as_ptr() as *mut _,
        };
        // SAFETY: the data lives across the call, which waits for the other side.
        unsafe {
            let mut process = 0;
            GetWindowThreadProcessId(first, Some(&mut process));
            let _ = AllowSetForegroundWindow(process);
            let mut heard = 0;
            SendMessageTimeoutW(
                first,
                WM_COPYDATA,
                WPARAM(0),
                LPARAM(&raw const data as isize),
                SMTO_ABORTIFHUNG,
                5_000,
                Some(&mut heard),
            )
            .0 != 0
                && heard == 1
        }
    }

    pub(super) fn release() {
        let Some(shell) = SHELL.take() else { return };
        if shell.tray.is_some() {
            icon(shell.window, false);
        }
        // SAFETY: a window of this thread and a handle of this program, neither used again.
        unsafe {
            let _ = DestroyWindow(shell.window);
            let _ = windows::Win32::Foundation::CloseHandle(shell.mutex);
        }
    }

    fn icon(window: HWND, add: bool) -> bool {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            ..Default::default()
        };
        for (to, from) in data.szTip.iter_mut().zip("Kovelyx-Essai".encode_utf16()) {
            *to = from;
        }
        // SAFETY: a shared icon, which is not to be freed, and data that lives across the call.
        unsafe {
            let own = LoadImageW(
                Some(module()),
                PCWSTR(1 as _),
                IMAGE_ICON,
                0,
                0,
                LR_DEFAULTSIZE | LR_SHARED,
            );
            data.hIcon = own
                .map(|icon| HICON(icon.0))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or_default();
            Shell_NotifyIconW(if add { NIM_ADD } else { NIM_DELETE }, &data).as_bool()
        }
    }

    impl Tray {
        /// Shows the icon with this menu. `false` when Windows does not take it.
        pub(crate) fn show(self, quit: impl Fn() + 'static) -> bool {
            SHELL.with_borrow_mut(|shell| {
                let Some(shell) = shell else { return false };
                let there = shell.tray.is_some() || icon(shell.window, true);
                shell.tray = there.then(|| Shown {
                    labels: self,
                    quit: std::rc::Rc::new(quit),
                });
                there
            })
        }
        pub(crate) fn remove() {
            SHELL.with_borrow_mut(|shell| {
                if let Some(shell) = shell
                    && shell.tray.take().is_some()
                {
                    icon(shell.window, false);
                }
            });
        }
    }

    /// Off the screen and the taskbar, with what plays going on.
    pub(crate) fn hide(window: isize) {
        // SAFETY: a window of this thread, or one that is gone.
        let _ = unsafe { ShowWindow(HWND(window as *mut _), SW_HIDE) };
    }
    /// The window as it was before it was hidden or minimised.
    pub(crate) fn show(window: isize) {
        let window = HWND(window as *mut _);
        // SAFETY: as in `hide`.
        unsafe {
            if !IsWindowVisible(window).as_bool() {
                let _ = ShowWindow(window, SW_SHOW);
            }
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }

    fn wake(link: Option<String>) {
        SHELL.with_borrow(|shell| {
            if let Some(shell) = shell {
                (shell.woken)(link);
            }
        });
    }

    /// The icon's menu. It has a message loop of its own, so nothing is borrowed while it is open.
    fn menu(window: HWND) {
        let shown = SHELL.with_borrow(|shell| {
            let shown = shell.as_ref()?.tray.as_ref()?;
            Some((shown.labels.clone(), shown.quit.clone()))
        });
        let Some((labels, quit)) = shown else { return };
        // SAFETY: a menu made and destroyed here, for a window of this thread.
        let chosen = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(menu, MF_STRING, OPEN, &HSTRING::from(&labels.open));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, QUIT, &HSTRING::from(&labels.quit));
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Without these two the menu stays when something else is clicked.
            let _ = SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None).0;
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen as usize
        };
        match chosen {
            OPEN => wake(None),
            QUIT => quit(),
            _ => {}
        }
    }

    unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match message {
            WM_COPYDATA => {
                // SAFETY: the system hands a structure and bytes that live until this returns.
                let link = unsafe {
                    let data = &*(l.0 as *const COPYDATASTRUCT);
                    if data.dwData != LINK || data.cbData > 8_192 {
                        return LRESULT(0);
                    }
                    let bytes = match data.cbData {
                        0 => &[],
                        length => std::slice::from_raw_parts(data.lpData as *const u8, length as usize),
                    };
                    std::str::from_utf8(bytes).unwrap_or_default().to_owned()
                };
                wake(Some(link).filter(|link| !link.is_empty()));
                return LRESULT(1);
            }
            TRAY => {
                match l.0 as u32 {
                    WM_LBUTTONDBLCLK => wake(None),
                    WM_RBUTTONUP => menu(window),
                    _ => {}
                }
                return LRESULT(0);
            }
            _ => {}
        }
        let again = SHELL.with(|shell| {
            let shell = shell.try_borrow().ok();
            let shell = shell.as_ref().and_then(|shell| shell.as_ref());
            shell.is_some_and(|shell| shell.taskbar_created == message && shell.tray.is_some())
        });
        if again {
            icon(window, true);
        }
        // SAFETY: exactly what the system passed.
        unsafe { DefWindowProcW(window, message, w, l) }
    }
}

#[cfg(unix)]
mod imp {
    use super::Woken;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::net::{UnixListener, UnixStream},
        path::{Path, PathBuf},
        sync::Mutex,
        time::Duration,
    };

    static SOCKET: Mutex<Option<PathBuf>> = Mutex::new(None);

    pub(super) fn claim(name: &str, root: &Path, link: Option<&str>, woken: Woken) -> bool {
        // A socket's path has to be short. Where there is no such folder it lies with the data.
        let folder = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| root.to_owned(), PathBuf::from);
        let socket = folder.join(format!("{name}.sock"));
        if tell(&socket, link.unwrap_or_default()).is_some() {
            return false;
        }
        // Nobody answers it, so it was left behind.
        let _ = std::fs::remove_file(&socket);
        let Ok(listener) = UnixListener::bind(&socket) else {
            return true;
        };
        *SOCKET.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(socket);
        let _ = std::thread::Builder::new()
            .name("nuvio-second-start".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut line = String::new();
                    let mut said = BufReader::new((&stream).take(8_193));
                    if said.read_line(&mut line).is_err() {
                        continue;
                    }
                    let _ = (&stream).write_all(b"1\n");
                    let link = line.trim();
                    woken((!link.is_empty()).then(|| link.to_owned()));
                }
            });
        true
    }

    fn tell(socket: &Path, link: &str) -> Option<()> {
        let mut first = UnixStream::connect(socket).ok()?;
        first.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        first.write_all(format!("{link}\n").as_bytes()).ok()?;
        let mut heard = [0; 1];
        first.read_exact(&mut heard).ok()
    }

    pub(super) fn release() {
        let socket = SOCKET
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(socket) = socket {
            let _ = std::fs::remove_file(socket);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_data_folder_has_a_name_of_its_own() {
        let name = |path: &str| name(Path::new(path));
        assert_eq!(name("/a/Nuvio"), name("/a/nuvio"));
        assert_ne!(name("/a/Nuvio"), name("/b/Nuvio"));
        assert!(name("/a").starts_with("NuvioGpui-") && name("/a").len() == 26);
    }
}
