#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod db;
mod embed;
mod gpu;
mod quad;
mod render;
mod state;
mod text;

use std::sync::mpsc::{Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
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
    /// 글로벌 단축키(Win+`)가 눌림 — 별도 리스너 스레드에서 전달됨.
    HotkeyPressed,
}

/// 워커 스레드 하나와 통신하기 위한 채널 묶음. ESC로 트레이화될 때 이 구조체 전체를
/// drop시키면(특히 wake_tx) 워커 스레드가 다음 루프 턴에 스스로 종료됨 — 모델/VocabPool/
/// DB 커넥션이 전부 그 스레드 소유라 같이 해제됨. Win+`으로 복귀 시 spawn_worker()를
/// 다시 불러 완전히 새 스레드로 재시작(기존 spawn()의 "DB 즉시복원 + 모델 비동기로드"
/// 로직을 그대로 재사용 — worker.rs는 손대지 않음).
struct WorkerHandle {
    shared_committed: Arc<Mutex<Vec<(String, f32)>>>,
    wake_tx: SyncSender<()>,
    new_items_tx: Sender<(String, i64)>,
    worker_results: Receiver<WorkerMsg>,
}

fn spawn_worker(proxy: EventLoopProxy<UserEvent>) -> WorkerHandle {
    let (shared_committed, wake_tx, new_items_tx, worker_results) = embed::worker::spawn(proxy);
    WorkerHandle { shared_committed, wake_tx, new_items_tx, worker_results }
}

struct App {
    window: Option<Arc<Window>>,
    gpu: Option<GpuState>,
    text: Option<TextEngine>,
    quad: Option<QuadRenderer>,
    state: AppState,
    worker: Option<WorkerHandle>,
    proxy: EventLoopProxy<UserEvent>,
    /// 앱 생애주기 내내 살아있어야 함 — drop되면 단축키 등록이 해제됨.
    hotkey_manager: Option<GlobalHotKeyManager>,
}

impl App {
    fn new(proxy: EventLoopProxy<UserEvent>) -> Self {
        Self {
            window: None,
            gpu: None,
            text: None,
            quad: None,
            state: AppState::new(),
            worker: None, // 시작 시엔 언로드 상태 — Win+`으로 처음 보일 때 로드됨
            proxy,
            hotkey_manager: None,
        }
    }

    /// 커밋 시점에 최신 스냅샷을 워커랑 공유하고, 새로 커밋된 인스턴스들은 DB 기록용으로
    /// 따로 보낸 다음, "재계산해줘" 신호를 보냄. 트레이화(워커 없음) 상태면 조용히 무시
    /// (창이 숨겨진 동안엔 키 입력 자체가 안 들어오니 이론상 안 불릴 케이스).
    fn notify_worker(&self, new_words: &[String]) {
        let Some(worker) = &self.worker else { return };
        let now = chrono::Utc::now().timestamp();
        for w in new_words {
            let _ = worker.new_items_tx.send((w.clone(), now));
        }
        {
            let mut guard = worker.shared_committed.lock().expect("committed 뮤텍스 poison");
            *guard = self.state.committed_words.clone();
        }
        let _ = worker.wake_tx.try_send(());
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
            .with_visible(false) // 기본 숨김 시작 — Win+`을 눌러야 보임(모델도 그때 로드)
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

        // 글로벌 단축키(Win+`) 등록. GlobalHotKeyManager는 winit 이벤트 루프랑 같은
        // 스레드에서 만들어야 한다고 문서에 명시돼있음(resumed()는 메인 스레드에서 호출됨).
        match GlobalHotKeyManager::new() {
            Ok(manager) => {
                let hotkey = HotKey::new(Some(Modifiers::SUPER), Code::Backquote);
                if let Err(err) = manager.register(hotkey) {
                    eprintln!("[hotkey] Win+` 등록 실패: {err}");
                }
                self.hotkey_manager = Some(manager);

                // WM_HOTKEY는 별도의 숨겨진 윈도우로 전달되고 global_hotkey가 내부적으로
                // crossbeam 채널에 쌓아줌 — 그 채널을 블로킹으로 기다렸다가 우리 이벤트
                // 루프를 깨우는 얇은 브릿지 스레드 하나만 있으면 됨.
                let proxy = self.proxy.clone();
                thread::spawn(move || {
                    let receiver = GlobalHotKeyEvent::receiver();
                    while let Ok(event) = receiver.recv() {
                        if event.state == HotKeyState::Pressed {
                            let _ = proxy.send_event(UserEvent::HotkeyPressed);
                        }
                    }
                });
            }
            Err(err) => eprintln!("[hotkey] 매니저 생성 실패: {err}"),
        }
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
                    Key::Named(NamedKey::Escape) => {
                        // 워커 전체를 버림 → wake_tx가 drop되며 워커 스레드가 다음 루프
                        // 턴에 스스로 종료(모델/VocabPool/DB 커넥션 전부 같이 해제됨).
                        // state.committed_words는 App 쪽에 이미 별도로 남아있어서 안 날아감.
                        self.worker = None;
                        if let Some(window) = &self.window {
                            window.set_visible(false);
                        }
                        return;
                    }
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

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::WorkerUpdate => {
                let mut dirty = false;
                if let Some(worker) = &self.worker {
                    while let Ok(msg) = worker.worker_results.try_recv() {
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
                }

                if dirty {
                    if let Some(window) = &self.window {
                        window.request_redraw();
                    }
                }
            }
            UserEvent::HotkeyPressed => {
                let Some(window) = &self.window else { return };
                // 숨겨진 상태일 때만 복귀 동작(중복 방지) — 창이 이미 보이는 중에
                // Win+`을 눌렀을 때는 아무 것도 안 함(토글 아님, "복귀" 전용 단축키).
                if window.is_visible() == Some(false) {
                    window.set_visible(true);
                    self.worker = Some(spawn_worker(self.proxy.clone()));
                    window.request_redraw();
                }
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

    let mut app = App::new(proxy);
    event_loop.run_app(&mut app).expect("이벤트 루프 실패");
}