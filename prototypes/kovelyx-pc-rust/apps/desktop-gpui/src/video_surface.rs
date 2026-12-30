//! Where libmpv draws the player's picture on Windows and macOS: a child window or an OpenGL layer
//! under everything GPUI draws, as the release has one under its overlay. The picture never leaves
//! the graphics card, and HDR and the display's own scaling work as they do there. Elsewhere, and
//! with `NUVIO_GPUI_VIDEO=software`, libmpv hands its frames to GPUI (`presentation.rs`).
//!
//! The window or view belongs to GPUI's thread and to one player. It goes when the player and its
//! libmpv are both done with it.

#[cfg(target_os = "macos")]
pub(crate) use layer::VideoSurface;
#[cfg(windows)]
pub(crate) use native::VideoSurface;

/// There is none on this platform.
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) struct VideoSurface(std::convert::Infallible);

#[cfg(not(any(windows, target_os = "macos")))]
impl VideoSurface {
    pub(crate) fn open(_: Option<isize>) -> Option<Self> {
        None
    }
    pub(crate) fn id(&self) -> i64 {
        match self.0 {}
    }
    pub(crate) fn place(&self, _: isize, _: [i32; 2]) {
        match self.0 {}
    }
}

/// The system's handle of a window, where a surface can go into it.
pub(crate) fn host(window: &gpui::Window) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr() as isize),
            _ => None,
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = window;
        None
    }
}

/// macOS: libmpv draws with OpenGL into a layer under GPUI's view (`native/macos/video_layer.m`).
#[cfg(target_os = "macos")]
mod layer {
    use nuvio_player::{
        macos_config as config,
        mpv_session::{LayerRenderer, MpvSession},
    };
    use std::{
        cell::Cell,
        ffi::{c_char, c_int, c_ulonglong, c_void},
        ptr,
        sync::Mutex,
    };

    type Draw = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int);
    unsafe extern "C" {
        fn nuvio_video_open() -> *mut c_void;
        fn nuvio_video_place(view: *mut c_void, host: *mut c_void, width: c_int, height: c_int);
        fn nuvio_video_close(view: *mut c_void);
        fn nuvio_video_lock(view: *mut c_void);
        fn nuvio_video_unlock(view: *mut c_void);
        fn nuvio_video_set_draw(view: *mut c_void, draw: Option<Draw>, context: *mut c_void);
        fn nuvio_video_request(view: *mut c_void);
        fn nuvio_video_counts(
            view: *mut c_void,
            drawn: *mut c_ulonglong,
            skipped: *mut c_ulonglong,
            depth: *mut c_int,
        );
        fn nuvio_video_screen(view: *mut c_void, headroom: *mut f64, peak: *mut f64);
        fn nuvio_video_set_range(view: *mut c_void, peak: f64, p3: bool);
        fn nuvio_video_symbol(context: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    unsafe extern "C" fn draw(context: *mut c_void, fbo: c_int, width: c_int, height: c_int, depth: c_int) {
        // SAFETY: the renderer that `attach` gave, alive until `detach` takes it back. The layer
        // calls this under its lock with its OpenGL context current.
        let renderer = unsafe { &*context.cast::<LayerRenderer>() };
        if width == 0 {
            renderer.skip();
        } else {
            renderer.draw(fbo, [width, height], depth);
        }
    }

    /// Shared by the player's view, which places it, and its libmpv thread, which draws into it.
    pub(crate) struct VideoSurface {
        view: *mut c_void,
        /// Only GPUI's thread asks and changes: the view it is under and its size there.
        placed: Cell<(isize, [i32; 2])>,
        renderer: Mutex<Option<Box<LayerRenderer>>>,
        /// What the picture and the screen were when the range was last chosen.
        range: Mutex<String>,
    }
    // SAFETY: only `place` uses `placed` and it stays on GPUI's thread. What the player's thread
    // calls is for any thread.
    unsafe impl Send for VideoSurface {}
    // SAFETY: as above.
    unsafe impl Sync for VideoSurface {}

    impl VideoSurface {
        /// Call on GPUI's thread.
        pub(crate) fn open(host: Option<isize>) -> Option<Self> {
            if cfg!(test) || std::env::var("NUVIO_GPUI_VIDEO").as_deref() == Ok("software") {
                return None;
            }
            let host = host?;
            // SAFETY: on GPUI's thread, the main one.
            let view = unsafe { nuvio_video_open() };
            if view.is_null() {
                return None;
            }
            let surface = Self {
                view,
                placed: Cell::new((0, [0; 2])),
                renderer: Mutex::default(),
                range: Mutex::default(),
            };
            surface.place(host, [1; 2]);
            Some(surface)
        }

        /// Fills a window of this app, moving there first if it is in another one. On GPUI's thread.
        pub(crate) fn place(&self, host: isize, size: [i32; 2]) {
            let size = size.map(|n| n.max(1));
            if self.placed.replace((host, size)) != (host, size) {
                // SAFETY: a live view of this thread, and GPUI's view of a window that is open.
                unsafe { nuvio_video_place(self.view, host as *mut c_void, size[0], size[1]) };
            }
        }

        /// On the player's thread, before the video is loaded.
        pub(crate) fn attach(&self, session: &MpvSession) -> bool {
            // SAFETY: the context is current while the renderer is made. The view outlives it.
            let made = unsafe {
                nuvio_video_lock(self.view);
                let made = LayerRenderer::attach(session, nuvio_video_symbol, nuvio_video_request, self.view);
                nuvio_video_unlock(self.view);
                made
            };
            let Ok(renderer) = made else { return false };
            let renderer = Box::new(renderer);
            let context = ptr::from_ref(&*renderer).cast_mut().cast();
            *self.renderer.lock().unwrap() = Some(renderer);
            // SAFETY: the box stays where it is until `detach`.
            unsafe { nuvio_video_set_draw(self.view, Some(draw), context) };
            true
        }

        /// HDR goes to the screen as it is where the screen can show it, and is toned down by libmpv
        /// where it cannot. On the player's thread, whenever the picture or the screen may have
        /// changed. Says what it chose if that is new.
        pub(crate) fn match_range(&self, session: &MpvSession) -> Option<String> {
            let gamma = session.string_or("video-params/gamma", "");
            if gamma.is_empty() {
                return None;
            }
            let (mut headroom, mut panel) = (1., 0.);
            // SAFETY: two numbers of this stack frame.
            unsafe { nuvio_video_screen(self.view, &mut headroom, &mut panel) };
            match std::env::var("NUVIO_GPUI_HDR").as_deref() {
                Ok("off") => headroom = 1.,
                // For a look at the path on a screen without the range.
                Ok("force") => headroom = headroom.max(2.),
                _ => {}
            }
            let hdr = config::hdr_detected(&gamma, headroom);
            let peak = config::normalized_hdr_metadata_max_nits(config::hdr_target_peak_from_candidates(
                panel, 0., headroom,
            ));
            // The layer has to be in the same primaries as what libmpv draws into it.
            let p3 = session.string_or("video-params/primaries", "") == "display-p3";
            let primaries = match (hdr, p3) {
                (false, _) => "auto",
                (true, true) => "display-p3",
                (true, false) => "bt.2020",
            };
            let chosen = config::hdr_state_key(hdr, &gamma, primaries, headroom, peak);
            if std::mem::replace(&mut *self.range.lock().unwrap(), chosen.clone()) == chosen {
                return None;
            }
            // SAFETY: a live view.
            unsafe { nuvio_video_set_range(self.view, if hdr { peak } else { 0. }, p3) };
            for (name, value) in config::hdr_target_options(hdr, primaries, peak) {
                // The release writes an empty `tone-mapping`, which libmpv refuses.
                if !value.is_empty() {
                    session.set_string(name, &value);
                }
            }
            Some(chosen)
        }

        /// On the player's thread, before the session ends.
        pub(crate) fn detach(&self) {
            let Some(renderer) = self.renderer.lock().unwrap().take() else {
                return;
            };
            // SAFETY: after `set_draw` nothing draws with it any more, and it goes with its context current.
            unsafe {
                nuvio_video_set_draw(self.view, None, ptr::null_mut());
                renderer.silence();
                nuvio_video_lock(self.view);
                drop(renderer);
                nuvio_video_unlock(self.view);
            }
        }

        /// Pictures drawn, pictures passed over while hidden, and the bits of a colour.
        pub(crate) fn counts(&self) -> (u64, u64, i32) {
            let (mut drawn, mut skipped, mut depth) = (0, 0, 0);
            // SAFETY: three numbers of this stack frame.
            unsafe { nuvio_video_counts(self.view, &mut drawn, &mut skipped, &mut depth) };
            (drawn, skipped, depth)
        }
    }

    impl Drop for VideoSurface {
        fn drop(&mut self) {
            self.detach();
            // SAFETY: given back once. The view goes on the main thread.
            unsafe { nuvio_video_close(self.view) };
        }
    }
}

#[cfg(windows)]
mod native {
    use std::{
        cell::Cell,
        sync::{Mutex, OnceLock},
    };
    use windows::{
        Win32::{
            Foundation::{HMODULE, HWND, LPARAM, LRESULT, WPARAM},
            Graphics::{
                Direct3D::D3D_DRIVER_TYPE_HARDWARE,
                Direct3D11::{
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FEATURE_D3D11_OPTIONS2,
                    D3D11_FEATURE_DATA_D3D11_OPTIONS2, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
                    ID3D11Texture2D,
                },
                Dxgi::{
                    Common::{DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
                    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISwapChain1,
                },
                Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH},
            },
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, IsWindow, PostMessageW, RegisterClassExW, SWP_NOACTIVATE,
                SWP_NOCOPYBITS, SWP_NOZORDER, SetParent, SetWindowPos, WM_CLOSE, WNDCLASSEXW, WS_CHILD,
                WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOPARENTNOTIFY, WS_VISIBLE,
            },
        },
        core::{PCWSTR, w},
    };

    const CLASS: PCWSTR = w!("NuvioGpuiVideoSurface");

    /// Shared by the player's view, which places it, and its libmpv thread, which draws into it.
    pub(crate) struct VideoSurface {
        window: isize,
        /// Only GPUI's thread asks and changes: the window it is in and its size there.
        placed: Placed,
        backdrop: Mutex<Option<IDXGISwapChain1>>,
    }

    struct Placed(Cell<(isize, [i32; 2])>);
    // SAFETY: `VideoSurface::place` is the only user, on GPUI's thread. The other owner of the
    // surface reads `window` alone.
    unsafe impl Sync for Placed {}

    unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: exactly what the system passed.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    fn hwnd(raw: isize) -> HWND {
        HWND(raw as *mut _)
    }

    impl VideoSurface {
        /// Call on GPUI's thread, whose message loop the window then uses.
        pub(crate) fn open(host: Option<isize>) -> Option<Self> {
            if cfg!(test) || std::env::var("NUVIO_GPUI_VIDEO").as_deref() == Ok("software") {
                return None;
            }
            let host = host?;
            // SAFETY: standard window creation with static names, on the thread that owns `host`.
            unsafe {
                let instance = GetModuleHandleW(None).ok()?.into();
                static REGISTERED: OnceLock<u16> = OnceLock::new();
                REGISTERED.get_or_init(|| {
                    RegisterClassExW(&WNDCLASSEXW {
                        cbSize: size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(procedure),
                        hInstance: instance,
                        hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                        lpszClassName: CLASS,
                        ..Default::default()
                    })
                });
                // Disabled: the mouse goes past it, and past libmpv's window inside, to GPUI.
                let window = CreateWindowExW(
                    WS_EX_NOPARENTNOTIFY,
                    CLASS,
                    w!(""),
                    WS_CHILD | WS_VISIBLE | WS_DISABLED | WS_CLIPSIBLINGS,
                    0,
                    0,
                    1,
                    1,
                    Some(hwnd(host)),
                    None,
                    Some(instance),
                    None,
                )
                .ok()?;
                Some(Self {
                    window: window.0 as isize,
                    placed: Placed(Cell::new((host, [1, 1]))),
                    backdrop: Mutex::default(),
                })
            }
        }

        /// What libmpv calls `wid`.
        pub(crate) fn id(&self) -> i64 {
            self.window as i64
        }

        /// Fills a window of this app, moving there first if it is in another one. On GPUI's thread.
        pub(crate) fn place(&self, host: isize, size: [i32; 2]) {
            let size = size.map(|n| n.max(1));
            let (parent, before) = self.placed.0.replace((host, size));
            if (parent, before) == (host, size) {
                return;
            }
            // SAFETY: moves and resizes a window of this thread within a live one of the same thread.
            unsafe {
                if !IsWindow(Some(hwnd(self.window))).as_bool() {
                    return;
                }
                if parent != host {
                    let _ = SetParent(hwnd(self.window), Some(hwnd(host)));
                }
                let _ = SetWindowPos(
                    hwnd(self.window),
                    None,
                    0,
                    0,
                    size[0],
                    size[1],
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS,
                );
            }
        }
    }

    impl VideoSurface {
        /// On the player's thread, before libmpv starts: puts black under the picture. Windows of
        /// GPUI's have nothing behind them, so without it the desktop shows where libmpv has not
        /// caught up with a new size, and between its last picture and the next thing on screen.
        /// Whether the graphics card shares the processor's memory (`unified_memory_gpu` in the
        /// release's `win32_util.rs`): libmpv then uses its fast profile.
        pub(crate) fn prepare(&self) -> bool {
            let Some(device) = device() else {
                return false;
            };
            if let Ok(black) = black(&device, hwnd(self.window))
                && let Ok(mut backdrop) = self.backdrop.lock()
            {
                *backdrop = Some(black);
            }
            integrated(&device)
        }
    }

    impl Drop for VideoSurface {
        fn drop(&mut self) {
            if let Ok(backdrop) = self.backdrop.get_mut() {
                *backdrop = None;
            }
            // Only its own thread may destroy a window; its default procedure does that here.
            // SAFETY: posting to a window that may already be gone fails without an effect.
            let _ = unsafe { PostMessageW(Some(hwnd(self.window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    fn device() -> Option<ID3D11Device> {
        let mut device = None;
        // SAFETY: the out-parameter lives on this stack frame.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .ok()
        .and(device)
    }

    fn integrated(device: &ID3D11Device) -> bool {
        let mut options = D3D11_FEATURE_DATA_D3D11_OPTIONS2::default();
        // SAFETY: `options` is the structure of this feature, and the size is its own.
        let known = unsafe {
            device.CheckFeatureSupport(
                D3D11_FEATURE_D3D11_OPTIONS2,
                (&raw mut options).cast(),
                size_of::<D3D11_FEATURE_DATA_D3D11_OPTIONS2>() as u32,
            )
        };
        known.is_ok() && options.UnifiedMemoryArchitecture.as_bool()
    }

    /// A few black pixels that the system stretches over the window, whatever size it gets.
    fn black(device: &ID3D11Device, window: HWND) -> windows::core::Result<IDXGISwapChain1> {
        const SIDE: u32 = 8;
        // SAFETY: a window of this app, and objects made here.
        unsafe {
            let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let chain = factory.CreateSwapChainForHwnd(
                device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: SIDE,
                    Height: SIDE,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                },
                None,
                None,
            )?;
            factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
            let picture: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut target = None;
            device.CreateRenderTargetView(&picture, None, Some(&mut target))?;
            if let Some(target) = target {
                device
                    .GetImmediateContext()?
                    .ClearRenderTargetView(&target, &[0., 0., 0., 1.]);
            }
            chain.Present(0, DXGI_PRESENT(0)).ok()?;
            Ok(chain)
        }
    }
}
