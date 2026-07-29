mod gpu;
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
use state::AppState;
use text::TextEngine;

const CURSOR_BLINK: Duration = Duration::from_millis(500);

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    text: Option<TextEngine>,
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

        let attrs = WindowAttributes::default()
            .with_fullscreen(Some(winit::window::Fullscreen::Borderless(None)))
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_title("독방의 위젯");

        let window = Arc::new(event_loop.create_window(attrs).expect("window 생성 실패"));
        window.set_ime_allowed(true);
        let gpu = GpuState::new(window.clone());
        let text = TextEngine::new(&gpu);

        self.gpu = Some(gpu);
        self.text = Some(text);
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
                if let (Some(gpu), Some(text)) = (&mut self.gpu, &mut self.text) {
                    render::redraw(gpu, text, &self.state, self.cursor_visible);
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