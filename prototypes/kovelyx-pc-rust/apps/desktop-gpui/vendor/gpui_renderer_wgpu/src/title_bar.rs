//! Nuvio: a window that draws its own title bar has it laid out below its content, whose coordinates then
//! begin at the corner of the content. Here the bar comes first again, as the window is shown.

use std::cell::Cell;

thread_local! {
    static BAR: Cell<u32> = const { Cell::new(0) };
}

/// How many rows at the end of the frames that this thread draws from now on belong above the others.
pub fn title_bar(rows: u32) {
    BAR.set(rows);
}

pub(crate) fn rows() -> u32 {
    BAR.get()
}

const SHADER: &str = "
@group(0) @binding(0) var frame: texture_2d<f32>;
@group(0) @binding(1) var<uniform> bar: vec4<i32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(index & 1u) * 2.0 - 1.0, 1.0 - f32(index & 2u), 0.0, 1.0);
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let last = i32(textureDimensions(frame).y);
    let row = select(at.y - bar.x, at.y + last - bar.x, at.y < bar.x);
    return textureLoad(frame, vec2<i32>(at.x, row), 0);
}
";

/// The frame as it was laid out, and what draws it into the window.
#[derive(Default)]
pub(crate) struct Turned {
    frame: Option<wgpu::Texture>,
    painter: Option<Painter>,
}

struct Painter {
    format: wgpu::TextureFormat,
    pipeline: wgpu::RenderPipeline,
    bar: wgpu::Buffer,
}

impl Turned {
    /// What to draw into instead of `window`.
    pub(crate) fn frame(&mut self, device: &wgpu::Device, window: &wgpu::Texture) -> wgpu::Texture {
        let same = |old: &wgpu::Texture| old.size() == window.size() && old.format() == window.format();
        let frame = self.frame.take().filter(same).unwrap_or_else(|| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("title_bar"),
                size: window.size(),
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: window.format(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        self.frame = Some(frame.clone());
        frame
    }

    pub(crate) fn forget(&mut self) {
        self.frame = None;
    }

    pub(crate) fn show(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        window: &wgpu::Texture,
        view: &wgpu::TextureView,
        rows: u32,
    ) {
        let Some(frame) = &self.frame else { return };
        let format = window.format();
        let painter = match &mut self.painter {
            Some(painter) if painter.format == format => painter,
            painter => painter.insert(Painter::new(device, format)),
        };
        let mut bar = [0; 16];
        bar[..4].copy_from_slice(&(rows as i32).to_ne_bytes());
        queue.write_buffer(&painter.bar, 0, &bar);
        let frame = frame.create_view(&wgpu::TextureViewDescriptor::default());
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("title_bar"),
            layout: &painter.pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&frame),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: painter.bar.as_entire_binding(),
                },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("title_bar"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("title_bar"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&painter.pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.draw(0..4, 0..1);
        }
        queue.submit(std::iter::once(encoder.finish()));
    }
}

impl Painter {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("title_bar"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("title_bar"),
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
                targets: &[Some(format.into())],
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
        let bar = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("title_bar"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { format, pipeline, bar }
    }
}
