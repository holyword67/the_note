use glyphon::{
    Attrs, Buffer as GlyphonBuffer, Color as GlyphonColor, Family, Metrics, Resolution, Shaping,
    TextArea, TextBounds, Wrap,
};

use crate::gpu::GpuState;
use crate::state::AppState;
use crate::text::{font_size_from_heat, word_attrs, TextEngine, BASE_FONT_SIZE};

const LINE_GAP: f32 = 8.0;
const INPUT_BOX_WIDTH: f32 = (crate::WINDOW_W * 0.6) as f32;
const INPUT_BOX_HEIGHT: f32 = (crate::WINDOW_H / 36.0) as f32;
const INPUT_BOX_PADDING: f32 = 10.0;
const BOTTOM_MARGIN: f32 = 16.0;
const SIDE_MARGIN: f32 = 16.0;

pub fn redraw(gpu: &mut GpuState, text: &mut TextEngine, state: &AppState, cursor_visible: bool) {
    let (win_w, win_h) = (gpu.config.width as f32, gpu.config.height as f32);

    text.viewport.update(
        &gpu.queue,
        Resolution { width: gpu.config.width, height: gpu.config.height },
    );

    let mut buffers: Vec<GlyphonBuffer> = Vec::new();
    let mut area_specs: Vec<(usize, f32, f32, TextBounds)> = Vec::new();

    build_input_area(text, state, cursor_visible, &mut buffers, &mut area_specs, win_w, win_h);
    build_bottom_lines(text, state, &mut buffers, &mut area_specs, win_w, win_h);

    let text_areas: Vec<TextArea> = area_specs
        .iter()
        .map(|(idx, left, top, bounds)| TextArea {
            buffer: &buffers[*idx],
            left: *left,
            top: *top,
            scale: 1.0,
            bounds: *bounds,
            default_color: GlyphonColor::rgb(230, 230, 230),
            custom_glyphs: &[],
        })
        .collect();

    text.renderer
        .prepare(
            &gpu.device,
            &gpu.queue,
            &mut text.font_system,
            &mut text.atlas,
            &text.viewport,
            text_areas,
            &mut text.swash_cache,
        )
        .expect("text prepare 실패");

    let frame = match gpu.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(f) => f,
        wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
        wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return,
        wgpu::CurrentSurfaceTexture::Outdated
        | wgpu::CurrentSurfaceTexture::Lost
        | wgpu::CurrentSurfaceTexture::Validation => {
            gpu.surface.configure(&gpu.device, &gpu.config);
            return;
        }
    };

    let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder =
        gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });

    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("main pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.02, g: 0.02, b: 0.03, a: 0.92 }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        text.renderer
            .render(&text.atlas, &text.viewport, &mut pass)
            .expect("text render 실패");
    }

    gpu.queue.submit(Some(encoder.finish()));
    gpu.queue.present(frame);

    text.atlas.trim();
}

fn build_input_area(
    text: &mut TextEngine,
    state: &AppState,
    cursor_visible: bool,
    buffers: &mut Vec<GlyphonBuffer>,
    area_specs: &mut Vec<(usize, f32, f32, TextBounds)>,
    win_w: f32,
    win_h: f32,
) {
    let box_left = (win_w - INPUT_BOX_WIDTH) / 2.0;
    let box_top = (win_h - INPUT_BOX_HEIGHT) / 2.0;
    let available = INPUT_BOX_WIDTH - INPUT_BOX_PADDING * 2.0;
    let bounds = TextBounds {
        left: box_left as i32,
        top: box_top as i32,
        right: (box_left + INPUT_BOX_WIDTH) as i32,
        bottom: (box_top + INPUT_BOX_HEIGHT) as i32,
    };

    let metrics = Metrics::new(BASE_FONT_SIZE, BASE_FONT_SIZE * 1.35);
    let mut buffer = GlyphonBuffer::new(&mut text.font_system, metrics);
    let text_width;
    {
        let mut buf = buffer.borrow_with(&mut text.font_system);
        buf.set_wrap(Wrap::None);
        buf.set_size(Some(4096.0), Some(INPUT_BOX_HEIGHT));
        let display = state.display_text();
        buf.set_text(
            &display,
            &Attrs::new().family(Family::SansSerif).color(GlyphonColor::rgb(230, 230, 230)),
            Shaping::Advanced,
            None,
        );
        text_width = buf.layout_runs().map(|r| r.line_w).fold(0.0_f32, f32::max);
    }

    let text_left = if text_width <= available {
        box_left + INPUT_BOX_PADDING
    } else {
        box_left + INPUT_BOX_PADDING - (text_width - available)
    };
    let text_top = box_top + (INPUT_BOX_HEIGHT - BASE_FONT_SIZE * 1.35) / 2.0;

    let idx = buffers.len();
    buffers.push(buffer);
    area_specs.push((idx, text_left, text_top, bounds));

    if cursor_visible {
        let cursor_x = if text_width <= available {
            (text_left + text_width).min(box_left + INPUT_BOX_WIDTH - INPUT_BOX_PADDING)
        } else {
            box_left + INPUT_BOX_WIDTH - INPUT_BOX_PADDING
        };
        let mut cursor_buf = GlyphonBuffer::new(&mut text.font_system, metrics);
        {
            let mut buf = cursor_buf.borrow_with(&mut text.font_system);
            buf.set_wrap(Wrap::None);
            buf.set_text(
                "|",
                &Attrs::new().family(Family::SansSerif).color(GlyphonColor::rgb(230, 230, 230)),
                Shaping::Advanced,
                None,
            );
            buf.shape_until_scroll(false); // TextArea는 &Buffer만 받으므로, 여기서 미리 셰이핑 끝내야 함
        }
        let idx = buffers.len();
        buffers.push(cursor_buf);
        area_specs.push((idx, cursor_x, text_top, bounds));
    }
}

fn build_bottom_lines(
    text: &mut TextEngine,
    state: &AppState,
    buffers: &mut Vec<GlyphonBuffer>,
    area_specs: &mut Vec<(usize, f32, f32, TextBounds)>,
    win_w: f32,
    win_h: f32,
) {
    if state.committed_words.is_empty() {
        return;
    }

    let full_bounds = TextBounds { left: 0, top: 0, right: win_w as i32, bottom: win_h as i32 };
    let available_width = win_w - SIDE_MARGIN * 2.0;

    // 줄 간격 기준은 전체 커밋된 단어 중 최대 heat로 잡음 (단순화 — 개별 단어 크기는
    // rich_text span에서 따로 적용되니, 여긴 "줄 간격이 너무 좁아 겹치지 않을 정도"만 보장)
    let max_heat = state.committed_words.iter().map(|(_, h)| *h).fold(0.0_f32, f32::max);
    let line_height = font_size_from_heat(max_heat) * 1.35 + LINE_GAP;

    let mut parts: Vec<String> = Vec::new();
    for (i, (word, _)) in state.committed_words.iter().enumerate() {
        if i > 0 {
            parts.push(" ".to_string());
        }
        parts.push(word.clone());
    }

    let mut attrs_list: Vec<Attrs> = Vec::new();
    let mut word_iter = state.committed_words.iter();
    for (i, part) in parts.iter().enumerate() {
        if part == " " && i > 0 {
            attrs_list.push(Attrs::new());
        } else if let Some((_, heat)) = word_iter.next() {
            attrs_list.push(word_attrs(*heat));
        }
    }

    let metrics = Metrics::new(BASE_FONT_SIZE, line_height);
    let mut buffer = GlyphonBuffer::new(&mut text.font_system, metrics);
    let total_height;
    {
        let mut buf = buffer.borrow_with(&mut text.font_system);
        buf.set_wrap(Wrap::WordOrGlyph);
        buf.set_size(Some(available_width), None);
        let spans: Vec<(&str, Attrs)> =
            parts.iter().map(|s| s.as_str()).zip(attrs_list.into_iter()).collect();
        buf.set_rich_text(spans, &Attrs::new(), Shaping::Advanced, None);
        let row_count = buf.layout_runs().count().max(1);
        total_height = row_count as f32 * line_height;
    }

    let top = win_h - BOTTOM_MARGIN - total_height;
    let idx = buffers.len();
    buffers.push(buffer);
    area_specs.push((idx, SIDE_MARGIN, top, full_bounds));
}