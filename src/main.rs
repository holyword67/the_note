mod db;
mod embed;
mod gpu;
mod quad;
mod render;
mod state;
mod text;

use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};

use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, NamedKey},
    window::{Window, WindowAttributes, WindowId, WindowLevel},
};

use embed::worker::WorkerMsg;
use gpu::GpuState;
use quad::QuadRenderer;
use state::{AppState, TopBarState};
use text::TextEngine;

const WINDOW_W: f64 = 320.0;
const WINDOW_H: f64 = 360.0;

/// 워커 스레드가 메인 이벤트 루프를 깨울 때 쓰는 커스텀 이벤트.
/// ControlFlow::Wait라 이게 없으면 백그라운드 결과가 나와도 화면이 안 깨어남.
#[derive(Debug)]
pub enum UserEvent {
    WorkerUpdate,
}

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    text: Option<TextEngine>,
    quad: Option<QuadRenderer>,
    state: AppState,
    shared_committed: Arc<Mutex<Vec<(String, f32)>>>,
    wake_tx: SyncSender<()>,
    new_items_tx: Sender<(String, i64)>,
    worker_results: Receiver<WorkerMsg>,
}

impl App {
    fn new(
        shared_committed: Arc<Mutex<Vec<(String, f32)>>>,
        wake_tx: SyncSender<()>,
        new_items_tx: Sender<(String, i64)>,
        worker_results: Receiver<WorkerMsg>,
    ) -> Self {
        Self {
            window: None,
            gpu: None,
            text: None,
            quad: None,
            state: AppState::new(),
            shared_committed,
            wake_tx,
            new_items_tx,
            worker_results,
        }
    }

    /// 커밋 시점에 최신 스냅샷을 워커랑 공유하고, 새로 커밋된 인스턴스들은 DB 기록용으로
    /// 따로 보낸 다음, "재계산해줘" 신호를 보냄.
    fn notify_worker(&self, new_words: &[String]) {
        let now = chrono::Utc::now().timestamp();
        for w in new_words {
            let _ = self.new_items_tx.send((w.clone(), now));
        }
        {
            let mut guard = self.shared_committed.lock().expect("committed 뮤텍스 poison");
            *guard = self.state.committed_words.clone();
        }
        let _ = self.wake_tx.try_send(());
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let win_width = WINDOW_W;
        let win_height = WINDOW_H;
        let logical_size = winit::dpi::LogicalSize::new(win_width, win_height);

        let mut attrs = WindowAttributes::default()
            .with_inner_size(logical_size)
            .with_decorations(false)
            .with_transparent(true)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_title("독방의 위젯");

        if let Some(monitor) = event_loop.primary_monitor() {
            let monitor_size = monitor.size();
            let scale_factor = monitor.scale_factor();

            let physical_win_width = (win_width * scale_factor) as u32;
            let physical_win_height = (win_height * scale_factor) as u32;

            let x = monitor_size.width.saturating_sub(physical_win_width) / 2;
            let y = monitor_size.height.saturating_sub(physical_win_height) / 2;

            attrs = attrs.with_position(winit::dpi::PhysicalPosition::new(x, y));
        } else {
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
                    Key::Named(NamedKey::Enter) => {
                        let new_words = self.state.on_enter();
                        self.notify_worker(&new_words);
                    }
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
                self.state.preedit.clear();
                for ch in text.chars() {
                    self.state.on_char(ch);
                }
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if let (Some(gpu), Some(text), Some(quad)) =
                    (&mut self.gpu, &mut self.text, &self.quad)
                {
                    render::redraw(gpu, text, quad, &self.state);
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: UserEvent) {
        let mut dirty = false;
        while let Ok(msg) = self.worker_results.try_recv() {
            match msg {
                WorkerMsg::Restored { committed_words } => {
                    self.state.committed_words = committed_words;
                }
                WorkerMsg::ModelReady => {
                    eprintln!("[embed] 모델 로드 완료");
                }
                WorkerMsg::ModelLoadFailed(err) => {
                    eprintln!("[embed] 모델 로드 실패: {err}");
                }
                WorkerMsg::Recomputed { heat, removed, top_bar } => {
                    self.state.committed_words.retain(|(w, _)| !removed.contains(w));
                    for (word, h) in self.state.committed_words.iter_mut() {
                        if let Some(new_heat) = heat.get(word) {
                            *h = *new_heat;
                        }
                    }

                    self.state.top_bar = match top_bar {
                        Some(keywords) => {
                            let top3: [String; 3] = [
                                keywords.top3.first().cloned().unwrap_or_default(),
                                keywords.top3.get(1).cloned().unwrap_or_default(),
                                keywords.top3.get(2).cloned().unwrap_or_default(),
                            ];
                            let inferred: [String; 2] = [
                                keywords.inferred.first().cloned().unwrap_or_default(),
                                keywords.inferred.get(1).cloned().unwrap_or_default(),
                            ];
                            TopBarState::Ready { top3, inferred }
                        }
                        None => TopBarState::Placeholder,
                    };
                }
            }
            dirty = true;
        }

        if dirty {
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
    }
}

fn main() {
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
        .expect("event loop 생성 실패");
    event_loop.set_control_flow(ControlFlow::Wait);

    let proxy = event_loop.create_proxy();
    let (shared_committed, wake_tx, new_items_tx, worker_results) = embed::worker::spawn(proxy);

    let mut app = App::new(shared_committed, wake_tx, new_items_tx, worker_results);
    event_loop.run_app(&mut app).expect("이벤트 루프 실패");
}