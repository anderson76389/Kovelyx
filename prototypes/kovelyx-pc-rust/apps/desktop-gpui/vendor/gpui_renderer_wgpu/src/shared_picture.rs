//! Nuvio: pictures that another graphics API drew into memory of the same graphics card. An image of
//! GPUI's whose id is registered here is drawn from that memory; its own bytes are never read.
//!
//! Whoever draws them must not draw into the memory again while [`Picture::busy`] says that it is
//! shown or that the graphics card still reads it.
use gpui::ImageId;
use gpui_util::collections::FxHashMap;
use parking_lot::Mutex;
use std::{
    os::fd::OwnedFd,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

/// The graphics card that GPUI draws with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GraphicsCard {
    /// `0000:00:02.0`, or empty when the driver does not say.
    pub pci: String,
    /// Only Vulkan takes pictures from outside.
    pub vulkan: bool,
    /// It shares the processor's memory.
    pub integrated: bool,
}

/// Memory of one plane, as `EGL_MESA_image_dma_buf_export` describes it.
#[derive(Debug)]
pub struct Memory {
    pub file: OwnedFd,
    pub width: u32,
    pub height: u32,
    /// Its bytes are blue, green, red, alpha instead of red, green, blue, alpha.
    pub blue_first: bool,
    pub modifier: u64,
    pub stride: u64,
    pub offset: u64,
}

pub struct Picture {
    pub(crate) memory: Memory,
    /// Renderers have a copy of it for as long as they show the picture or the card may read it.
    pub(crate) shown: Arc<()>,
    refused: AtomicBool,
    on_refusal: Box<dyn Fn() + Send + Sync>,
}

impl Picture {
    /// `on_refusal` is called when GPUI cannot use the memory, on its thread.
    pub fn new(memory: Memory, on_refusal: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            memory,
            shown: Arc::default(),
            refused: AtomicBool::new(false),
            on_refusal: Box::new(on_refusal),
        })
    }
    pub fn busy(&self) -> bool {
        Arc::strong_count(&self.shown) > 1
    }
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }
    pub(crate) fn refuse(&self) {
        if !self.refused.swap(true, Ordering::AcqRel) {
            (self.on_refusal)();
        }
    }
}

fn pictures() -> &'static Mutex<FxHashMap<ImageId, Arc<Picture>>> {
    static PICTURES: OnceLock<Mutex<FxHashMap<ImageId, Arc<Picture>>>> = OnceLock::new();
    PICTURES.get_or_init(Mutex::default)
}
fn card() -> &'static Mutex<Option<GraphicsCard>> {
    static CARD: Mutex<Option<GraphicsCard>> = Mutex::new(None);
    &CARD
}

/// The image `id` is this picture until [`forget`] is called with the same id.
pub fn register(id: ImageId, picture: Arc<Picture>) {
    pictures().lock().insert(id, picture);
}
pub fn forget(id: ImageId) {
    pictures().lock().remove(&id);
}
pub(crate) fn find(id: ImageId) -> Option<Arc<Picture>> {
    pictures().lock().get(&id).cloned()
}

/// Known once the first window is open.
pub fn graphics_card() -> Option<GraphicsCard> {
    card().lock().clone()
}
pub(crate) fn uses(info: &wgpu::AdapterInfo) {
    *card().lock() = Some(GraphicsCard {
        pci: info.device_pci_bus_id.to_ascii_lowercase(),
        vulkan: info.backend == wgpu::Backend::Vulkan && info.device_type != wgpu::DeviceType::Cpu,
        integrated: info.device_type == wgpu::DeviceType::IntegratedGpu,
    });
}

/// Makes the memory a texture of this device.
pub(crate) fn import(device: &wgpu::Device, memory: &Memory) -> anyhow::Result<wgpu::Texture> {
    use anyhow::Context as _;
    use wgpu::hal::{MemoryFlags, TextureDescriptor, api::Vulkan};
    let size = wgpu::Extent3d {
        width: memory.width,
        height: memory.height,
        depth_or_array_layers: 1,
    };
    let format = if memory.blue_first {
        wgpu::TextureFormat::Bgra8Unorm
    } else {
        wgpu::TextureFormat::Rgba8Unorm
    };
    let file = memory.file.try_clone().context("shared picture: no file left")?;
    // SAFETY: the device lives as long as the borrow, and nothing is destroyed through it.
    let raw = unsafe { device.as_hal::<Vulkan>() }.context("shared picture: not Vulkan")?;
    let description = TextureDescriptor {
        label: Some("shared picture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUses::RESOURCE,
        memory_flags: MemoryFlags::empty(),
        texture_binding_view_dimension: None,
        view_formats: Vec::new(),
    };
    // SAFETY: the file is a DMA-BUF with this layout, as its exporter said. The call owns the copy.
    let texture = unsafe {
        raw.texture_from_dmabuf_fd(
            file,
            &description,
            memory.modifier,
            memory.stride,
            memory.offset,
        )
    };
    let texture = texture.map_err(|error| anyhow::anyhow!("shared picture: {error}"))?;
    drop(raw);
    // SAFETY: made by this device from the same description. Its contents are there: the other side
    // waits for the card before it gives the picture away.
    Ok(unsafe {
        device.create_texture_from_hal::<Vulkan>(
            texture,
            &wgpu::TextureDescriptor {
                label: Some("shared picture"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::TextureUses::RESOURCE,
            true,
        )
    })
}
