//! Nuvio: the last picture a window showed, laid over its next ones, so that a page can fade into another.
//! `gpui_renderer_d3d11` has the same. There the last picture can be read back from the window; here it has
//! to be kept while it may be needed.

use std::cell::Cell;

/// How the last picture lies over the frame that is drawn next.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LastFrame {
    /// Take the picture that was kept last. Otherwise the one taken before is used again.
    pub take: bool,
    /// How much of the new frame is seen, from 0 to 1.
    pub shown: f32,
    /// The colour both pages lie on.
    pub ground: [f32; 3],
}

thread_local! {
    static NEXT: Cell<Option<LastFrame>> = const { Cell::new(None) };
    static KEEP: Cell<bool> = const { Cell::new(false) };
}

/// Lays the last picture over the next frame that this thread draws. It has to be asked for again for
/// every frame. A page can be drawn twice before it is shown, as when a key goes up at once: the picture
/// that the first one asked to take is still taken.
pub fn lay_last_frame(mut over: LastFrame) {
    over.take |= NEXT.take().is_some_and(|before| before.take);
    NEXT.set(Some(over));
}

/// Whether the next frame that this thread draws is to be kept, for a page that may give way to another.
pub fn keep_frame(keep: bool) {
    KEEP.set(keep);
}

pub(crate) fn asked() -> Option<LastFrame> {
    NEXT.take()
}

pub(crate) fn kept() -> bool {
    KEEP.take()
}

const SHADER: &str = "
struct Params { ground: vec3<f32>, shown: f32 }
@group(0) @binding(0) var last_frame: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 2.0 - 1.0, 1.0 - f32(index & 2u), 0.0, 1.0);
}

// The new frame is `shown` strong over the last one, which goes at the same pace: both over the ground.
@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let left = 1.0 - params.shown;
    let last = textureLoad(last_frame, vec2<i32>(position.xy), 0);
    let color = last.rgb * left + params.ground * last.a * params.shown;
    return vec4<f32>(color * left, last.a * left);
}
";

/// The pictures of one window, and what draws them.
#[derive(Default)]
pub(crate) struct LastFrames {
    kept: Option<wgpu::Texture>,
    fading: Option<wgpu::Texture>,
    painter: Option<Painter>,
}

struct Painter {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
}

impl LastFrames {
    /// Copies `frame` before it is shown.
    pub(crate) fn keep(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &wgpu::Texture) {
        if !frame.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            return;
        }
        let same = |old: &wgpu::Texture| old.size() == frame.size() && old.format() == frame.format();
        let copy = self.kept.take().filter(same).unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("last_frame"),
                size: frame.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: frame.format(),
                usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("last_frame_keep"),
        });
        encoder.copy_texture_to_texture(frame.as_image_copy(), copy.as_image_copy(), frame.size());
        queue.submit(std::iter::once(encoder.finish()));
        self.kept = Some(copy);
    }

    /// Nothing is to be faded from the picture that was kept.
    pub(crate) fn forget(&mut self) {
        self.kept = None;
    }

    /// Draws the last picture over `frame`, and lets go of it when nobody asks for it.
    pub(crate) fn lay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &wgpu::Texture,
        view: &wgpu::TextureView,
        over: Option<LastFrame>,
    ) {
        let Some(over) = over else {
            self.fading = None;
            return;
        };
        if over.take {
            self.fading = self.kept.take();
        }
        let Some(last) = self.fading.as_ref().filter(|last| last.size() == frame.size()) else {
            return;
        };
        let format = frame.format();
        let painter = match &mut self.painter {
            Some(painter) if painter.format == format => painter,
            painter => painter.insert(Painter::new(device, format)),
        };
        let shown = over.shown.clamp(0., 1.);
        let [red, green, blue] = over.ground;
        let mut params = [0; 16];
        for (place, value) in params.chunks_exact_mut(4).zip([red, green, blue, shown]) {
            place.copy_from_slice(&value.to_ne_bytes());
        }
        queue.write_buffer(&painter.params, 0, &params);
        let last = last.create_view(&wgpu::TextureViewDescriptor::default());
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("last_frame"),
            layout: &painter.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&last),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: painter.params.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("last_frame_lay"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("last_frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            let new = f64::from(shown);
            pass.set_pipeline(&painter.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.set_blend_constant(wgpu::Color {
                r: new,
                g: new,
                b: new,
                a: new,
            });
            pass.draw(0..4, 0..1);
        }
        queue.submit(std::iter::once(encoder.finish()));
    }
}

impl Painter {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("last_frame"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::Constant,
            operation: wgpu::BlendOperation::Add,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("last_frame"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState {
                        color: add,
                        alpha: add,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("last_frame_params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            format,
            pipeline,
            params,
        }
    }
}
