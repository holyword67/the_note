mod gpu;
mod quad;
mod render;
mod state;
mod text;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowAttributes, WindowId, WindowLevel},
};

use gpu::GpuState;
use quad::QuadRenderer;
use state::AppState;
use text::TextEngine;

const CURSOR_BLINK: Duration = Duration::from_millis(500);
const WINDOW_W: f64 = 320.0;
const WINDOW_H: f64 = 360.0;
struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    text: Option<TextEngine>,
    quad: Option<QuadRenderer>,
    state: AppState,
    cursor_visible: bool,
    last_blink: Instant,
}

impl App {
    fn new() -> Self {
        Self {
            window: None,
            gpu: None,
            text: None,
            quad: None,
            state: AppState::new(),
            cursor_visible: true,
            last_blink: Instant::now(),
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        // 창 크기 정의
        let win_width = WINDOW_W;
        let win_height = WINDOW_H;
        let logical_size = winit::dpi::LogicalSize::new(win_width, win_height);

        let mut attrs = WindowAttributes::default()
            .with_inner_size(logical_size)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_title("독방의 위젯");

        // 1. 주 모니터 정보를 가져와서 동적으로 중앙 위치 계산
        if let Some(monitor) = event_loop.primary_monitor() {
            let monitor_size = monitor.size(); // PhysicalSize (실제 픽셀 크기)
            let scale_factor = monitor.scale_factor(); // 배율 (예: 150%면 1.5)

            // 논리적 크기를 물리적 크기로 변환
            let physical_win_width = (win_width * scale_factor) as u32;
            let physical_win_height = (win_height * scale_factor) as u32;

            // 정중앙 좌표 계산 (화면 크기 - 창 크기) / 2
            let x = monitor_size.width.saturating_sub(physical_win_width) / 2;
            let y = monitor_size.height.saturating_sub(physical_win_height) / 2;

            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y));
        } else {
            // 2. 모니터 정보를 못 가져온 경우 1920x1080 중앙으로 폴백 (하드코딩)
            let x = (1920.0 - win_width) / 2.0;
            let y = (1080.0 - win_height) / 2.0;
            attrs = attrs.with_position(winit::dpi::LogicalPosition::new(x, y));
        }

        let window = Arc::new(event_loop.create_window(attrs).expect("window 생성 실패"));
        window.set_ime_allowed(true);
        let gpu = GpuState::new(window.clone());
        let text = TextEngine::new(&gpu);
        let quad = QuadRenderer::new(&gpu);

        self.gpu = Some(gpu);
        self.text = Some(text);
        self.quad = Some(quad);
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                match event.logical_key {
                    Key::Named(NamedKey::Enter) => self.state.on_enter(),
                    Key::Named(NamedKey::Space) => self.state.on_space(),
                    Key::Named(NamedKey::Backspace) => self.state.on_backspace(),
                    Key::Character(ref s) => {
                        for ch in s.chars() {
                            self.state.on_char(ch);
                        }
                    }
                    _ => {}
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Ime(winit::event::Ime::Preedit(text, _cursor)) => {
                self.state.preedit = text;
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::Ime(winit::event::Ime::Commit(text)) => {
                self.state.preedit.clear(); // 문서상 Commit 직전에 빈 Preedit이 오지만, 방어적으로 한 번 더 비움
                for ch in text.chars() {
                    self.state.on_char(ch);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.last_blink.elapsed() >= CURSOR_BLINK {
                    self.cursor_visible = !self.cursor_visible;
                    self.last_blink = Instant::now();
                }
                if let (Some(gpu), Some(text), Some(quad)) =
                    (&mut self.gpu, &mut self.text, &self.quad)
                {
                    render::redraw(gpu, text, quad, &self.state, self.cursor_visible);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().expect("event loop 생성 실패");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut app = App::new();
    event_loop.run_app(&mut app).expect("이벤트 루프 실패");
}