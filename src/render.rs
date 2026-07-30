use glyphon::{
    Attrs, Buffer as GlyphonBuffer, Color as GlyphonColor, Family, Metrics, Resolution, Shaping,
    TextArea, TextBounds, Wrap,
};

use crate::gpu::GpuState;
use crate::quad::QuadRenderer;
use crate::state::{AppState, TopBarState};
use crate::text::{word_attrs, TextEngine, BASE_FONT_SIZE};

const LINE_GAP: f32 = 8.0;
const INPUT_BOX_WIDTH: f32 = (crate::WINDOW_W * 0.6) as f32;   // 192.0
const INPUT_BOX_HEIGHT: f32 = (crate::WINDOW_H / 18.0) as f32; // 20.0
const INPUT_BOX_PADDING: f32 = 10.0;
const BOTTOM_MARGIN: f32 = 16.0;
const SIDE_MARGIN: f32 = 16.0;
const INPUT_BOX_COLOR: [f32; 4] = [0.01, 0.01, 0.015, 0.99];
const TOP_BAR_HEIGHT: f32 = (crate::WINDOW_H / 8.0) as f32; // 45.0
const TOP_BAR_BOX_HEIGHT: f32 = 28.0;

fn input_box_rect(win_w: f32, win_h: f32) -> (f32, f32, f32, f32) {
    let box_left = (win_w - INPUT_BOX_WIDTH) / 2.0;
    let box_top = (win_h - INPUT_BOX_HEIGHT) / 2.0;
    (box_left, box_top, INPUT_BOX_WIDTH, INPUT_BOX_HEIGHT)
}

pub fn redraw(gpu: &mut GpuState, text: &mut TextEngine, quad: &QuadRenderer, state: &AppState) {
    let (win_w, win_h) = (gpu.config.width as f32, gpu.config.height as f32);

    text.viewport.update(
        &gpu.queue,
        Resolution { width: gpu.config.width, height: gpu.config.height },
    );

    let (box_left, box_top, box_w, box_h) = input_box_rect(win_w, win_h);
    quad.update_input_box_rect(&gpu.queue, win_w, win_h, box_left, box_top, box_w, box_h, INPUT_BOX_COLOR);

    // 배경 사각형만 TOP_BAR_HEIGHT보다 얇게, 그 행 안에서 세로 중앙 정렬.
    let top_bar_box_top = (TOP_BAR_HEIGHT - TOP_BAR_BOX_HEIGHT) / 2.0;
    quad.update_top_bar_rect(
        &gpu.queue,
        win_w,
        win_h,
        0.0,
        top_bar_box_top,
        win_w,
        TOP_BAR_BOX_HEIGHT,
        INPUT_BOX_COLOR,
    );

    let mut back_buffers: Vec<GlyphonBuffer> = Vec::new();
    let mut back_specs: Vec<(usize, f32, f32, TextBounds)> = Vec::new();
    build_bottom_lines(text, state, &mut back_buffers, &mut back_specs, win_w, win_h);
    let back_areas: Vec<TextArea> = back_specs
        .iter()
        .map(|(idx, left, top, bounds)| TextArea {
            buffer: &back_buffers[*idx],
            left: *left,
            top: *top,
            scale: 1.0,
            bounds: *bounds,
            default_color: GlyphonColor::rgb(230, 230, 230),
            custom_glyphs: &[],
        })
        .collect();
    text.renderer_back
        .prepare(
            &gpu.device,
            &gpu.queue,
            &mut text.font_system,
            &mut text.atlas,
            &text.viewport,
            back_areas,
            &mut text.swash_cache,
        )
        .expect("bottom text prepare 실패");

    let mut front_buffers: Vec<GlyphonBuffer> = Vec::new();
    let mut front_specs: Vec<(usize, f32, f32, TextBounds)> = Vec::new();
    build_top_bar(text, state, &mut front_buffers, &mut front_specs, win_w);
    build_input_area(text, state, &mut front_buffers, &mut front_specs, win_w, win_h);
    let front_areas: Vec<TextArea> = front_specs
        .iter()
        .map(|(idx, left, top, bounds)| TextArea {
            buffer: &front_buffers[*idx],
            left: *left,
            top: *top,
            scale: 1.0,
            bounds: *bounds,
            default_color: GlyphonColor::rgb(230, 230, 230),
            custom_glyphs: &[],
        })
        .collect();
    text.renderer_front
        .prepare(
            &gpu.device,
            &gpu.queue,
            &mut text.font_system,
            &mut text.atlas,
            &text.viewport,
            front_areas,
            &mut text.swash_cache,
        )
        .expect("input text prepare 실패");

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

        text.renderer_back
            .render(&text.atlas, &text.viewport, &mut pass)
            .expect("bottom text render 실패");

        quad.render(&mut pass);

        text.renderer_front
            .render(&text.atlas, &text.viewport, &mut pass)
            .expect("input text render 실패");
    }

    gpu.queue.submit(Some(encoder.finish()));
    gpu.queue.present(frame);

    text.atlas.trim();
}

fn build_top_bar(
    text: &mut TextEngine,
    state: &AppState,
    buffers: &mut Vec<GlyphonBuffer>,
    area_specs: &mut Vec<(usize, f32, f32, TextBounds)>,
    win_w: f32,
) {
    let bounds = TextBounds { left: 0, top: 0, right: win_w as i32, bottom: TOP_BAR_HEIGHT as i32 };

    let metrics = Metrics::new(BASE_FONT_SIZE, BASE_FONT_SIZE * 1.35);
    let mut buffer = GlyphonBuffer::new(&mut text.font_system, metrics);
    {
        let mut buf = buffer.borrow_with(&mut text.font_system);
        buf.set_wrap(Wrap::None);
        buf.set_size(Some(win_w - SIDE_MARGIN * 2.0), Some(TOP_BAR_HEIGHT));

        match &state.top_bar {
            TopBarState::Placeholder => {
                buf.set_text(
                    "모델 로딩 중...",
                    &Attrs::new()
                        .family(Family::SansSerif)
                        .color(GlyphonColor::rgb(120, 120, 130)),
                    Shaping::Advanced,
                    None,
                );
            }
            TopBarState::Ready { top3, inferred } => {
                let mut parts: Vec<&str> = Vec::new();
                let mut attrs_list: Vec<Attrs> = Vec::new();

                for (i, w) in top3.iter().enumerate() {
                    if i > 0 {
                        parts.push("  ");
                        attrs_list.push(Attrs::new());
                    }
                    parts.push(w);
                    attrs_list.push(word_attrs(0.8));
                }

                parts.push("   ·   ");
                attrs_list.push(
                    Attrs::new().family(Family::SansSerif).color(GlyphonColor::rgb(90, 90, 100)),
                );

                for (i, w) in inferred.iter().enumerate() {
                    if i > 0 {
                        parts.push("  ");
                        attrs_list.push(Attrs::new());
                    }
                    parts.push(w);
                    attrs_list.push(
                        Attrs::new()
                            .family(Family::SansSerif)
                            .color(GlyphonColor::rgb(140, 140, 150)),
                    );
                }

                let spans: Vec<(&str, Attrs)> =
                    parts.into_iter().zip(attrs_list.into_iter()).collect();
                buf.set_rich_text(spans, &Attrs::new(), Shaping::Advanced, None);
            }
        }

        buf.shape_until_scroll(false);
    }

    let text_top = (TOP_BAR_HEIGHT - BASE_FONT_SIZE * 1.35) / 2.0;
    let idx = buffers.len();
    buffers.push(buffer);
    area_specs.push((idx, SIDE_MARGIN, text_top, bounds));
}

fn build_input_area(
    text: &mut TextEngine,
    state: &AppState,
    buffers: &mut Vec<GlyphonBuffer>,
    area_specs: &mut Vec<(usize, f32, f32, TextBounds)>,
    win_w: f32,
    win_h: f32,
) {
    let (box_left, box_top, box_w, box_h) = input_box_rect(win_w, win_h);
    let available = box_w - INPUT_BOX_PADDING * 2.0;
    let bounds = TextBounds {
        left: box_left as i32,
        top: box_top as i32,
        right: (box_left + box_w) as i32,
        bottom: (box_top + box_h) as i32,
    };

    let metrics = Metrics::new(BASE_FONT_SIZE, BASE_FONT_SIZE * 1.35);
    let mut buffer = GlyphonBuffer::new(&mut text.font_system, metrics);
    let text_width;
    {
        let mut buf = buffer.borrow_with(&mut text.font_system);
        buf.set_wrap(Wrap::None);
        buf.set_size(Some(4096.0), Some(box_h));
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
    let text_top = box_top + (box_h - BASE_FONT_SIZE * 1.35) / 2.0;

    let idx = buffers.len();
    buffers.push(buffer);
    area_specs.push((idx, text_left, text_top, bounds));

    // 항상 보이는 정적 커서(깜빡임 없음)
    let cursor_x = if text_width <= available {
        (text_left + text_width).min(box_left + box_w - INPUT_BOX_PADDING)
    } else {
        box_left + box_w - INPUT_BOX_PADDING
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
        buf.shape_until_scroll(false);
    }
    let idx = buffers.len();
    buffers.push(cursor_buf);
    area_specs.push((idx, cursor_x, text_top, bounds));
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

    // heat이 더 이상 크기에 영향 안 줘서(굵기/밝기만) 줄높이는 항상 고정값.
    let line_height = BASE_FONT_SIZE * 1.35 + LINE_GAP;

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