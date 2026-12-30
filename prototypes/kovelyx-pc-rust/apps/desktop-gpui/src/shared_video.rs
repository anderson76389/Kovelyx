//! The player's picture on the graphics card, on Linux. libmpv draws with OpenGL into textures whose
//! memory GPUI reads with Vulkan (`vendor/gpui_renderer_wgpu`), on the same card and without a copy.
//! The release gives it a surface of GTK's instead. Here the picture is an image of GPUI's like any
//! other: it goes under the controls, into the floating window and into the pages with a trailer, on
//! X11 and on Wayland.
//!
//! Where the card, its driver or GPUI cannot do it, and with `NUVIO_GPUI_VIDEO=software`, libmpv
//! hands over frames that went through the processor (`presentation.rs`).
//!
//! Everything about OpenGL happens on the thread that made the [`Stage`].
use gpui::RenderImage;
use gpui_renderer_wgpu::shared_picture::{self, Memory, Picture};
use image::{Frame, RgbaImage};
use libloading::Library;
use nuvio_player::mpv_session::{MpvSession, OpenGlRenderer};
use std::{
    ffi::{CStr, c_char, c_void},
    fs::File,
    os::fd::{AsFd, FromRawFd, OwnedFd},
    path::Path,
    ptr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::mpsc::Sender;

type Handle = *mut c_void;
type Result<T> = std::result::Result<T, &'static str>;

/// The newest picture, the one before it, one on screen and two that the card still reads. Most
/// videos never need the last ones, and a buffer is only made when no other is free.
const BUFFERS: usize = 5;
/// The largest side of a window that is drawn into at its full size.
const WIDEST: i32 = 8_192;

const EGL_NONE: i32 = 0x3038;
const EGL_EXTENSIONS: i32 = 0x3055;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_PLATFORM_DEVICE: u32 = 0x313F;
const EGL_DRM_RENDER_NODE_FILE: i32 = 0x3377;
const EGL_GL_TEXTURE_2D: u32 = 0x30B1;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_FRAMEBUFFER: u32 = 0x8D40;
const GL_RGBA8: u32 = 0x8058;
/// `DRM_FORMAT_ABGR8888`, `XBGR8888`, `ARGB8888` and `XRGB8888`: red first, then blue first.
const RED_FIRST: [i32; 2] = [i32::from_le_bytes(*b"AB24"), i32::from_le_bytes(*b"XB24")];
const BLUE_FIRST: [i32; 2] = [i32::from_le_bytes(*b"AR24"), i32::from_le_bytes(*b"XR24")];
const UNKNOWN_MODIFIER: u64 = 0x00ff_ffff_ffff_ffff;

macro_rules! functions {
    ($name:ident { $($field:ident $symbol:literal: fn($($argument:ty),*) $(-> $result:ty)?;)* }) => {
        struct $name { $($field: unsafe extern "C" fn($($argument),*) $(-> $result)?,)* }
        impl $name {
            /// # Safety
            ///
            /// `find` gives the functions of those names.
            unsafe fn load(find: Resolve) -> Option<Self> {
                Some(Self { $($field: {
                    // SAFETY: the prototype is the one of the specification.
                    unsafe {
                        std::mem::transmute::<
                            unsafe extern "C" fn(),
                            unsafe extern "C" fn($($argument),*) $(-> $result)?,
                        >(find($symbol.as_ptr())?)
                    }
                },)* })
            }
        }
    };
}
type Resolve = unsafe extern "C" fn(*const c_char) -> Option<unsafe extern "C" fn()>;

functions!(Egl {
    query_string c"eglQueryString": fn(Handle, i32) -> *const c_char;
    initialize c"eglInitialize": fn(Handle, *mut i32, *mut i32) -> u32;
    bind_api c"eglBindAPI": fn(u32) -> u32;
    choose_config c"eglChooseConfig": fn(Handle, *const i32, *mut Handle, i32, *mut i32) -> u32;
    create_context c"eglCreateContext": fn(Handle, Handle, Handle, *const i32) -> Handle;
    destroy_context c"eglDestroyContext": fn(Handle, Handle) -> u32;
    make_current c"eglMakeCurrent": fn(Handle, Handle, Handle, Handle) -> u32;
    query_devices c"eglQueryDevicesEXT": fn(i32, *mut Handle, *mut i32) -> u32;
    device_string c"eglQueryDeviceStringEXT": fn(Handle, i32) -> *const c_char;
    platform_display c"eglGetPlatformDisplayEXT": fn(u32, Handle, *const i32) -> Handle;
    create_image c"eglCreateImageKHR": fn(Handle, Handle, u32, Handle, *const i32) -> Handle;
    destroy_image c"eglDestroyImageKHR": fn(Handle, Handle) -> u32;
    describe c"eglExportDMABUFImageQueryMESA": fn(Handle, Handle, *mut i32, *mut i32, *mut u64) -> u32;
    export c"eglExportDMABUFImageMESA": fn(Handle, Handle, *mut i32, *mut i32, *mut i32) -> u32;
});
functions!(Gl {
    string c"glGetString": fn(u32) -> *const c_char;
    gen_textures c"glGenTextures": fn(i32, *mut u32);
    delete_textures c"glDeleteTextures": fn(i32, *const u32);
    bind_texture c"glBindTexture": fn(u32, u32);
    texture_storage c"glTexStorage2D": fn(u32, i32, u32, i32, i32);
    gen_framebuffers c"glGenFramebuffers": fn(i32, *mut u32);
    delete_framebuffers c"glDeleteFramebuffers": fn(i32, *const u32);
    bind_framebuffer c"glBindFramebuffer": fn(u32, u32);
    attach_texture c"glFramebufferTexture2D": fn(u32, u32, u32, u32, i32);
    framebuffer_status c"glCheckFramebufferStatus": fn(u32) -> u32;
    color_mask c"glColorMask": fn(u8, u8, u8, u8);
    clear_color c"glClearColor": fn(f32, f32, f32, f32);
    clear c"glClear": fn(u32);
    finish c"glFinish": fn();
});

/// OpenGL on the card that GPUI uses. It stays for the life of the process: every player has a
/// context of its own on the same display.
struct Card {
    egl: Egl,
    resolve: Resolve,
    display: Handle,
    config: Handle,
    /// For hardware decoding.
    render_node: File,
    _library: Library,
}
// SAFETY: EGL's functions can be called from any thread, and nothing here changes once it is made.
unsafe impl Send for Card {}
unsafe impl Sync for Card {}

/// The card could not do it once, so the next videos do not try.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

fn card() -> Option<&'static Card> {
    static CARD: OnceLock<Option<Card>> = OnceLock::new();
    CARD.get_or_init(|| {
        Card::open()
            .inspect_err(|why| log::info!("video goes through the processor: {why}"))
            .ok()
    })
    .as_ref()
}

unsafe extern "C" fn resolve(_: *mut c_void, name: *const c_char) -> *mut c_void {
    // SAFETY: libmpv passes the name of an OpenGL function.
    let found = card().and_then(|card| unsafe { (card.resolve)(name) });
    found.map_or(ptr::null_mut(), |function| function as *mut c_void)
}

/// `0000:00:02.0` of a device of the kernel's, such as `/dev/dri/renderD128`.
fn pci_of(node: &Path) -> Option<String> {
    let device = Path::new("/sys/class/drm").join(node.file_name()?).join("device");
    let device = std::fs::canonicalize(device).ok()?;
    Some(device.file_name()?.to_str()?.to_ascii_lowercase())
}

/// Whether a list of extensions, which spaces part, has all of these.
fn has(extensions: &str, wanted: &[&str]) -> bool {
    let has = |wanted: &&str| extensions.split_ascii_whitespace().any(|one| one == *wanted);
    wanted.iter().all(has)
}

/// As Mesa reads its variables.
fn switched_on(value: &str) -> bool {
    !["", "0", "n", "no", "f", "false", "off"].contains(&value.to_ascii_lowercase().as_str())
}

/// # Safety
///
/// `text` is null or a string that nobody changes meanwhile.
unsafe fn text(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: as the caller said.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

impl Card {
    fn open() -> Result<Self> {
        let used = shared_picture::graphics_card().ok_or("no window is open yet")?;
        if !used.vulkan {
            return Err("GPUI does not draw with Vulkan");
        }
        // Mesa crashes when it is asked for a graphics card then.
        if std::env::var("LIBGL_ALWAYS_SOFTWARE").is_ok_and(|value| switched_on(&value)) {
            return Err("OpenGL is told to run on the processor");
        }
        // SAFETY: the system's EGL, with the prototypes of its specification.
        unsafe {
            let library = Library::new("libEGL.so.1").map_err(|_| "there is no libEGL")?;
            let resolve = *library
                .get::<Resolve>(b"eglGetProcAddress\0")
                .map_err(|_| "libEGL has no eglGetProcAddress")?;
            let egl = Egl::load(resolve).ok_or("EGL is too old")?;
            let client = text((egl.query_string)(ptr::null_mut(), EGL_EXTENSIONS));
            let devices = has(&client, &["EGL_EXT_platform_device"])
                && (has(&client, &["EGL_EXT_device_base"]) || has(&client, &["EGL_EXT_device_enumeration"]));
            if !devices {
                return Err("EGL does not list the graphics cards");
            }
            let (mut found, mut count) = ([ptr::null_mut(); 16], 0);
            if (egl.query_devices)(16, found.as_mut_ptr(), &mut count) == 0 {
                return Err("EGL lists no graphics card");
            }
            let mut nodes = found[..count.clamp(0, 16) as usize].iter().filter_map(|device| {
                let node = text((egl.device_string)(*device, EGL_DRM_RENDER_NODE_FILE));
                (!node.is_empty()).then_some((*device, node))
            });
            // With one card there is nothing to tell apart when its driver does not say where it is.
            let (device, node) = if used.pci.is_empty() {
                nodes.next().filter(|_| nodes.next().is_none())
            } else {
                nodes.find(|(_, node)| pci_of(Path::new(node)).is_some_and(|pci| pci == used.pci))
            }
            .ok_or("EGL does not have the card that GPUI draws with")?;
            let render_node = File::options()
                .read(true)
                .write(true)
                .open(&node)
                .map_err(|_| "the graphics card cannot be opened")?;
            let display = (egl.platform_display)(EGL_PLATFORM_DEVICE, device, [EGL_NONE].as_ptr());
            if display.is_null() || (egl.initialize)(display, ptr::null_mut(), ptr::null_mut()) == 0 {
                return Err("EGL does not start on this card");
            }
            let extensions = text((egl.query_string)(display, EGL_EXTENSIONS));
            let wanted = [
                "EGL_MESA_image_dma_buf_export",
                "EGL_KHR_surfaceless_context",
                "EGL_KHR_gl_texture_2D_image",
            ];
            if !has(&extensions, &wanted) {
                return Err("the driver does not share pictures");
            }
            let mut config = ptr::null_mut();
            if !has(&extensions, &["EGL_KHR_no_config_context"]) {
                // Any that can draw with OpenGL: EGL_SURFACE_TYPE 0, EGL_RENDERABLE_TYPE OPENGL.
                let wanted = [0x3033, 0, 0x3040, 8, EGL_NONE];
                let mut count = 0;
                let chosen = (egl.choose_config)(display, wanted.as_ptr(), &mut config, 1, &mut count);
                if chosen == 0 || count < 1 {
                    return Err("EGL has no configuration for OpenGL");
                }
            }
            Ok(Self {
                egl,
                resolve,
                display,
                config,
                render_node,
                _library: library,
            })
        }
    }
}

/// Whether libmpv may try. It is not known until the first [`Stage`] whether it can.
pub(crate) fn wanted() -> bool {
    !cfg!(test)
        && !GIVEN_UP.load(Ordering::Relaxed)
        && std::env::var("NUVIO_GPUI_VIDEO").as_deref() != Ok("software")
        && card().is_some()
}

/// Whether the graphics card shares the processor's memory, as Intel's do. libmpv's best filters are too
/// much for most of those, and 4K then loses frames.
pub(crate) fn integrated() -> bool {
    shared_picture::graphics_card().is_some_and(|card| card.integrated)
}

/// An OpenGL context, current on the thread that made it until it is dropped.
struct Context {
    card: &'static Card,
    gl: Gl,
    raw: Handle,
}
impl Context {
    fn new(card: &'static Card) -> Result<Self> {
        let egl = &card.egl;
        // SAFETY: a live display, and lists that end.
        unsafe {
            if (egl.bind_api)(EGL_OPENGL_API) == 0 {
                return Err("EGL has no OpenGL");
            }
            // 3.3 core, for which drivers give the newest that they have.
            let version = [0x3098, 3, 0x30FB, 3, 0x30FD, 1, EGL_NONE];
            let raw = (egl.create_context)(card.display, card.config, ptr::null_mut(), version.as_ptr());
            if raw.is_null() {
                return Err("the card has no OpenGL 3.3");
            }
            if (egl.make_current)(card.display, ptr::null_mut(), ptr::null_mut(), raw) == 0 {
                (egl.destroy_context)(card.display, raw);
                return Err("OpenGL needs a window here");
            }
            let Some(gl) = Gl::load(card.resolve) else {
                (egl.make_current)(card.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
                (egl.destroy_context)(card.display, raw);
                return Err("OpenGL is too old");
            };
            let context = Self { card, gl, raw };
            // GL_RENDERER: one of these is no graphics card.
            let name = text((context.gl.string)(0x1F01)).to_ascii_lowercase();
            if ["llvmpipe", "softpipe", "swrast", "swiftshader"]
                .iter()
                .any(|software| name.contains(software))
            {
                return Err("OpenGL runs on the processor");
            }
            Ok(context)
        }
    }
}
impl Drop for Context {
    fn drop(&mut self) {
        let egl = &self.card.egl;
        // SAFETY: made by `new`, and nobody else has it.
        unsafe {
            (egl.make_current)(
                self.card.display,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            );
            (egl.destroy_context)(self.card.display, self.raw);
        }
    }
}

unsafe extern "C" {
    fn madvise(address: *mut c_void, length: usize, advice: i32) -> i32;
}

/// An image of this size whose pixels nobody reads.
fn blank([width, height]: [i32; 2]) -> Result<Arc<RenderImage>> {
    /// A multiple of every size that a page has.
    const PAGE: usize = 0x1_0000;
    let (width, height) = (width as u32, height as u32);
    let mut pixels = vec![0_u8; width as usize * height as usize * 4];
    // The allocator clears memory that it had before, and keeps it when the video ends: megabytes for
    // each video. Given back, these pages take none and still read as zero.
    let start = pixels.as_ptr().align_offset(PAGE);
    if let Some(length) = pixels.len().checked_sub(start).map(|length| length & !(PAGE - 1))
        && length > 0
    {
        // SAFETY: whole pages of this buffer, private memory of the process that is zero before and
        // after. MADV_DONTNEED is 4.
        unsafe { madvise(pixels.as_mut_ptr().add(start).cast(), length, 4) };
    }
    let pixels = RgbaImage::from_raw(width, height, pixels).ok_or("there is no image of this size")?;
    Ok(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

/// A texture, and the image that GPUI knows it by. The image is made once: one for each picture would
/// reserve and clear its unused pixels every time.
struct Buffer {
    texture: u32,
    framebuffer: u32,
    size: [i32; 2],
    picture: Arc<Picture>,
    image: Arc<RenderImage>,
    /// Counts up with every picture drawn, in any buffer.
    drawn: u64,
}

pub(crate) struct Stage {
    // Dropped first: libmpv frees what it has with the context current.
    video: OpenGlRenderer,
    buffers: Vec<Buffer>,
    context: Context,
    wake: Sender<()>,
    drawn: u64,
}

impl Stage {
    /// On the thread that draws, before libmpv opens the video.
    pub(crate) fn new(session: &MpvSession, wake: Sender<()>) -> Result<Self> {
        let made = Self::make(session, wake);
        if let Err(why) = &made {
            log::warn!("video goes through the processor: {why}");
            GIVEN_UP.store(true, Ordering::Relaxed);
        }
        made
    }
    fn make(session: &MpvSession, wake: Sender<()>) -> Result<Self> {
        let context = Context::new(card().ok_or("the graphics card cannot share pictures")?)?;
        // Whether it shares them is only known by trying, and must be before libmpv chooses a decoder.
        let trial = context.buffer([64, 64], wake.clone())?;
        context.release(&trial);
        let node = context.card.render_node.as_fd();
        // SAFETY: `context` is current on this thread and outlives `video`; the card is never closed.
        let video = unsafe { OpenGlRenderer::attach(session, wake.clone(), resolve, node) };
        Ok(Self {
            video: video.map_err(|_| "libmpv does not draw with this OpenGL")?,
            buffers: Vec::with_capacity(BUFFERS),
            context,
            wake,
            drawn: 0,
        })
    }

    pub(crate) fn skip(&self) -> Result<()> {
        self.video.skip().map_err(|_| "Could not skip a frame.")
    }

    /// GPUI could not use a picture. There is no point in drawing another.
    pub(crate) fn refused(&self) -> bool {
        let refused = self.buffers.iter().any(|buffer| buffer.picture.refused());
        if refused {
            log::warn!("video goes through the processor: GPUI cannot read the shared pictures");
            GIVEN_UP.store(true, Ordering::Relaxed);
        }
        refused
    }

    /// Draws the current picture. There is none when every buffer is still on its way to the screen.
    pub(crate) fn draw(&mut self, size: [i32; 2]) -> Result<Option<Arc<RenderImage>>> {
        let size = size.map(|side| side.clamp(1, WIDEST));
        let Some(at) = self.free(size)? else {
            return Ok(None);
        };
        let gl = &self.context.gl;
        let buffer = &mut self.buffers[at];
        self.video
            .draw(buffer.framebuffer as i32, size, GL_RGBA8 as i32)
            .map_err(|_| "Video rendering failed.")?;
        // SAFETY: the context is current, and the framebuffer is this buffer's.
        unsafe {
            // What libmpv leaves in alpha says nothing. GL_COLOR_BUFFER_BIT.
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, buffer.framebuffer);
            (gl.color_mask)(0, 0, 0, 1);
            (gl.clear_color)(0., 0., 0., 1.);
            (gl.clear)(0x4000);
            (gl.color_mask)(1, 1, 1, 1);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, 0);
            // GPUI does not wait for another API, so the picture has to be done before it gets it.
            (gl.finish)();
        }
        self.drawn += 1;
        buffer.drawn = self.drawn;
        Ok(Some(buffer.image.clone()))
    }

    /// A buffer of this size that nobody looks at.
    fn free(&mut self, size: [i32; 2]) -> Result<Option<usize>> {
        // The newest picture and the one before it can still be painted.
        let recent = self.drawn.saturating_sub(1);
        let idle = |buffer: &Buffer| (buffer.drawn == 0 || buffer.drawn < recent) && !buffer.picture.busy();
        // The ones of another size go first.
        let mut at = 0;
        while at < self.buffers.len() {
            if self.buffers[at].size != size && idle(&self.buffers[at]) {
                let gone = self.buffers.swap_remove(at);
                self.context.release(&gone);
            } else {
                at += 1;
            }
        }
        let fits = |buffer: &Buffer| buffer.size == size && idle(buffer);
        if let Some(at) = self.buffers.iter().position(fits) {
            return Ok(Some(at));
        }
        if self.buffers.len() >= BUFFERS {
            return Ok(None);
        }
        self.buffers.push(self.context.buffer(size, self.wake.clone())?);
        Ok(Some(self.buffers.len() - 1))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // What GPUI made of a picture keeps the memory for as long as it is shown.
        for buffer in &self.buffers {
            self.context.release(buffer);
        }
    }
}

impl Context {
    /// A texture that another API on the card can read, and the memory it is in.
    fn buffer(&self, size: [i32; 2], wake: Sender<()>) -> Result<Buffer> {
        let (gl, egl, display) = (&self.gl, &self.card.egl, self.card.display);
        let (mut texture, mut framebuffer) = (0, 0);
        // SAFETY: the context is current; every pointer is to a value on this stack.
        unsafe {
            (gl.gen_textures)(1, &mut texture);
            (gl.bind_texture)(GL_TEXTURE_2D, texture);
            (gl.texture_storage)(GL_TEXTURE_2D, 1, GL_RGBA8, size[0], size[1]);
            (gl.bind_texture)(GL_TEXTURE_2D, 0);
            (gl.gen_framebuffers)(1, &mut framebuffer);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, framebuffer);
            // GL_COLOR_ATTACHMENT0.
            (gl.attach_texture)(GL_FRAMEBUFFER, 0x8CE0, GL_TEXTURE_2D, texture, 0);
            let status = (gl.framebuffer_status)(GL_FRAMEBUFFER);
            (gl.bind_framebuffer)(GL_FRAMEBUFFER, 0);
            let memory = if status == 0x8CD5 {
                let name = ptr::without_provenance_mut(texture as usize);
                let image =
                    (egl.create_image)(display, self.raw, EGL_GL_TEXTURE_2D, name, [EGL_NONE].as_ptr());
                let memory = self.export(image, size);
                if !image.is_null() {
                    (egl.destroy_image)(display, image);
                }
                memory
            } else {
                Err("OpenGL does not draw into a texture of this size")
            };
            match memory.and_then(|memory| Ok((memory, blank(size)?))) {
                Ok((memory, image)) => {
                    // The thread that draws finds out about it on its next turn.
                    let picture = Picture::new(memory, move || {
                        let _ = wake.try_send(());
                    });
                    shared_picture::register(image.id, picture.clone());
                    Ok(Buffer {
                        texture,
                        framebuffer,
                        size,
                        picture,
                        image,
                        drawn: 0,
                    })
                }
                Err(why) => {
                    (gl.delete_framebuffers)(1, &framebuffer);
                    (gl.delete_textures)(1, &texture);
                    Err(why)
                }
            }
        }
    }

    /// # Safety
    ///
    /// `image` is null or an image of this display.
    unsafe fn export(&self, image: Handle, size: [i32; 2]) -> Result<Memory> {
        const REFUSED: &str = "the driver does not share this picture";
        let (egl, display) = (&self.card.egl, self.card.display);
        if image.is_null() {
            return Err(REFUSED);
        }
        let (mut format, mut planes, mut modifiers) = (0, 0, [UNKNOWN_MODIFIER; 4]);
        // SAFETY: four planes are the most a format has, and the count is read first.
        unsafe {
            if (egl.describe)(display, image, &mut format, &mut planes, ptr::null_mut()) == 0
                || planes != 1
                || (egl.describe)(display, image, &mut format, &mut planes, modifiers.as_mut_ptr()) == 0
            {
                return Err(REFUSED);
            }
            let blue_first = BLUE_FIRST.contains(&format);
            if modifiers[0] == UNKNOWN_MODIFIER || !(blue_first || RED_FIRST.contains(&format)) {
                return Err("the driver does not say how the picture is stored");
            }
            let (mut file, mut stride, mut offset) = (-1, 0, 0);
            if (egl.export)(display, image, &mut file, &mut stride, &mut offset) == 0 || file < 0 {
                return Err(REFUSED);
            }
            Ok(Memory {
                file: OwnedFd::from_raw_fd(file),
                width: size[0] as u32,
                height: size[1] as u32,
                blue_first,
                modifier: modifiers[0],
                stride: stride as u64,
                offset: offset as u64,
            })
        }
    }

    fn release(&self, buffer: &Buffer) {
        shared_picture::forget(buffer.image.id);
        // SAFETY: made by `buffer` with this context, which is current.
        unsafe {
            (self.gl.delete_framebuffers)(1, &buffer.framebuffer);
            (self.gl.delete_textures)(1, &buffer.texture);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_are_whole_words() {
        let list = "EGL_KHR_image EGL_MESA_image_dma_buf_export ";
        assert!(has(list, &["EGL_KHR_image", "EGL_MESA_image_dma_buf_export"]));
        assert!(!has(list, &["EGL_KHR"]));
        assert!(!has("", &["EGL_KHR_image"]));
    }

    #[test]
    fn a_variable_of_mesas_is_on_unless_it_says_no() {
        assert!(switched_on("1") && switched_on("true") && switched_on("YES"));
        assert!(!switched_on("") && !switched_on("0") && !switched_on("False"));
    }

    #[test]
    fn a_blank_image_has_its_size_and_no_colour() {
        let image = blank([1281, 721]).unwrap();
        let size = image.size(0);
        assert_eq!([size.width.0, size.height.0], [1281, 721]);
        assert!(image.as_bytes(0).unwrap().iter().all(|byte| *byte == 0));
        assert!(blank([1, 1]).is_ok());
    }

    #[test]
    fn the_formats_are_those_of_drm() {
        assert_eq!(RED_FIRST[0], 0x3432_4241);
        assert_eq!(BLUE_FIRST[1], 0x3432_5258);
    }
}
