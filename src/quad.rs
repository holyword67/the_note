use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::gpu::GpuState;

const SHADER_SRC: &str = r#"
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct QuadVertex {
    position: [f32; 2],
    color: [f32; 4],
}

/// 각진 사각형(quad) 두 개(입력창 배경 + 상단바 배경)를 채우는 렌더러.
/// 파이프라인/셰이더는 공유하고, vertex buffer만 두 개 따로 둠.
pub struct QuadRenderer {
    pipeline: wgpu::RenderPipeline,
    input_box_buffer: wgpu::Buffer,
    top_bar_buffer: wgpu::Buffer,
}

impl QuadRenderer {
    pub fn new(gpu: &GpuState) -> Self {
        let shader = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SRC.into()),
        });

        let pipeline_layout =
            gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("quad pipeline layout"),
                bind_group_layouts: &[],
                immediate_size: 0,
            });

        let vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<QuadVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    offset: 0,
                    shader_location: 0,
                    format: wgpu::VertexFormat::Float32x2,
                },
                wgpu::VertexAttribute {
                    offset: std::mem::size_of::<[f32; 2]>() as wgpu::BufferAddress,
                    shader_location: 1,
                    format: wgpu::VertexFormat::Float32x4,
                },
            ],
        };

        let pipeline = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("quad pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(vertex_layout)],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: gpu.config.format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let initial = [QuadVertex { position: [0.0, 0.0], color: [0.0, 0.0, 0.0, 0.0] }; 6];
        let input_box_buffer = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("input box quad vertex buffer"),
            contents: bytemuck::cast_slice(&initial),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        let top_bar_buffer = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("top bar quad vertex buffer"),
            contents: bytemuck::cast_slice(&initial),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });

        Self { pipeline, input_box_buffer, top_bar_buffer }
    }

    fn write_rect(
        buffer: &wgpu::Buffer,
        queue: &wgpu::Queue,
        win_w: f32,
        win_h: f32,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
    ) {
        let right = left + width;
        let bottom = top + height;

        let to_ndc_x = |x: f32| (x / win_w) * 2.0 - 1.0;
        let to_ndc_y = |y: f32| 1.0 - (y / win_h) * 2.0;

        let (x0, x1) = (to_ndc_x(left), to_ndc_x(right));
        let (y0, y1) = (to_ndc_y(top), to_ndc_y(bottom));

        let vertices = [
            QuadVertex { position: [x0, y0], color },
            QuadVertex { position: [x0, y1], color },
            QuadVertex { position: [x1, y1], color },
            QuadVertex { position: [x0, y0], color },
            QuadVertex { position: [x1, y1], color },
            QuadVertex { position: [x1, y0], color },
        ];

        queue.write_buffer(buffer, 0, bytemuck::cast_slice(&vertices));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_input_box_rect(
        &self,
        queue: &wgpu::Queue,
        win_w: f32,
        win_h: f32,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
    ) {
        Self::write_rect(&self.input_box_buffer, queue, win_w, win_h, left, top, width, height, color);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_top_bar_rect(
        &self,
        queue: &wgpu::Queue,
        win_w: f32,
        win_h: f32,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
    ) {
        Self::write_rect(&self.top_bar_buffer, queue, win_w, win_h, left, top, width, height, color);
    }

    pub fn render(&self, pass: &mut wgpu::RenderPass) {
        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.top_bar_buffer.slice(..));
        pass.draw(0..6, 0..1);
        pass.set_vertex_buffer(0, self.input_box_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }
}