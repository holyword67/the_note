use glyphon::{
    Attrs, Cache, Color as GlyphonColor, Family, FontSystem, Metrics, SwashCache, TextAtlas,
    TextRenderer, Viewport, Weight,
};

use crate::gpu::GpuState;

pub const BASE_FONT_SIZE: f32 = 9.0;
pub const MAX_FONT_SIZE: f32 = 12.0;

pub struct TextEngine {
    pub font_system: FontSystem,
    pub swash_cache: SwashCache,
    pub _cache: Cache,
    pub viewport: Viewport,
    pub atlas: TextAtlas,
    // 레이어 분리용: 하단 흐르는 텍스트(뒤)와 입력창 텍스트(앞)를 각자 다른 TextRenderer로
    // 그려서, 그 사이에 quad(입력창 배경)를 끼워넣을 수 있게 함.
    // 그리기 순서: renderer_back -> quad -> renderer_front (뒤에서 앞으로)
    pub renderer_back: TextRenderer,
    pub renderer_front: TextRenderer,
}

impl TextEngine {
    pub fn new(gpu: &GpuState) -> Self {
        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&gpu.device);
        let viewport = Viewport::new(&gpu.device, &cache);
        // atlas를 먼저 완성한 뒤 그 &mut 참조로 renderer들을 만듦 (순서 중요)
        let mut atlas = TextAtlas::new(&gpu.device, &gpu.queue, &cache, gpu.config.format);
        let renderer_back =
            TextRenderer::new(&mut atlas, &gpu.device, wgpu::MultisampleState::default(), None);
        let renderer_front =
            TextRenderer::new(&mut atlas, &gpu.device, wgpu::MultisampleState::default(), None);

        Self {
            font_system,
            swash_cache,
            _cache: cache,
            viewport,
            atlas,
            renderer_back,
            renderer_front,
        }
    }
}

/// count: 이 아이템(스페이스 단위)과 완전히 같은 문자열을 가진 커밋 아이템 개수 (자기 자신 포함, 최소 1)
pub fn heat_from_count(count: u32) -> f32 {
    // 더미 계산 — Phase 2에서 벡터 유사도 가중 합산으로 교체 예정
    (((count as f32) - 1.0) * 0.25).clamp(0.0, 1.0)
}

pub fn font_size_from_heat(heat: f32) -> f32 {
    BASE_FONT_SIZE + (MAX_FONT_SIZE - BASE_FONT_SIZE) * heat
}

pub fn word_attrs(heat: f32) -> Attrs<'static> {
    let size = font_size_from_heat(heat);
    let brightness = (140.0 + (255.0 - 140.0) * heat) as u8;
    Attrs::new()
        .family(Family::SansSerif)
        .metrics(Metrics::new(size, size * 1.35))
        .weight(if heat > 0.55 { Weight::BOLD } else { Weight::NORMAL })
        .color(GlyphonColor::rgb(brightness, brightness, brightness))
}