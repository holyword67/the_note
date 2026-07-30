use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

use winit::event_loop::EventLoopProxy;

use crate::text::heat_from_count;
use crate::UserEvent;

use super::{EmbedEngine, TopBarKeywords};

/// 이 코사인 유사도 이상이면 "비슷한 아이템"으로 세서 heat에 반영.
/// 실측 없이 임의로 정한 값(가설, 하드코딩).
const SIMILARITY_THRESHOLD: f32 = 0.7;

/// 워커 스레드가 메인 스레드로 보내는 결과.
pub enum WorkerMsg {
    ModelReady,
    ModelLoadFailed(String),
    /// heat 재계산 + (조건 맞으면) top-bar 추론까지 한 번에 묶은 결과.
    /// top_bar가 None이면 서로 다른 단어 3개 미만이라 아직 추론 못 함.
    Recomputed { heat: HashMap<String, f32>, top_bar: Option<TopBarKeywords> },
}

/// 워커 스레드를 띄우고, 메인 스레드에서 쓸 핸들 3개를 돌려준다:
/// - shared_committed: 메인이 커밋할 때마다 여기에 최신 스냅샷을 써넣음
/// - wake_tx: "스냅샷 갱신됨, 재계산해줘" 신호 (채널 꽉 차있으면 무시해도 됨 —
///   워커는 항상 최신 스냅샷을 읽으니까 빠른 연속 커밋이 자연스럽게 병합됨)
/// - results_rx: 워커의 계산 결과. 메인의 user_event 핸들러에서 드레인.
pub fn spawn(
    proxy: EventLoopProxy<UserEvent>,
) -> (Arc<Mutex<Vec<(String, f32)>>>, SyncSender<()>, Receiver<WorkerMsg>) {
    let shared_committed = Arc::new(Mutex::new(Vec::<(String, f32)>::new()));
    let (wake_tx, wake_rx) = sync_channel::<()>(1);
    let (results_tx, results_rx) = sync_channel::<WorkerMsg>(8);

    let shared_for_thread = shared_committed.clone();

    thread::spawn(move || {
        let engine = match EmbedEngine::load() {
            Ok(e) => e,
            Err(err) => {
                let _ = results_tx.send(WorkerMsg::ModelLoadFailed(err.to_string()));
                let _ = proxy.send_event(UserEvent::WorkerUpdate);
                return;
            }
        };
        let _ = results_tx.send(WorkerMsg::ModelReady);
        let _ = proxy.send_event(UserEvent::WorkerUpdate);

        // 문자열 → 문맥화 임베딩(L2 정규화됨) 캐시. 같은 단어를 다시 커밋해도 forward를
        // 다시 안 돌리려고 워커 수명 내내 들고 있음(무한정 커지는 채로 방치 중 — 백로그).
        let mut cache: HashMap<String, Vec<f32>> = HashMap::new();

        loop {
            if wake_rx.recv().is_err() {
                break; // 메인 종료로 wake_tx 드롭됨 → 워커도 정리하고 종료
            }

            let snapshot = shared_for_thread.lock().expect("committed 뮤텍스 poison").clone();
            if snapshot.is_empty() {
                continue;
            }

            // 1. 새로 등장한 단어만 embed() 돌려서 캐시 채움 (heavy, transformer forward).
            for (word, _) in &snapshot {
                if !cache.contains_key(word) {
                    match engine.embed(word) {
                        Ok(v) => {
                            cache.insert(word.clone(), v);
                        }
                        Err(err) => eprintln!("[embed] '{word}' 임베딩 실패: {err}"),
                    }
                }
            }

            // 2. 페어와이즈 코사인 유사도로 heat 계산 (문자열 단위 — 같은 단어 반복은
            //    한 번만 계산하고 재사용).
            let mut heat: HashMap<String, f32> = HashMap::new();
            for (word_i, _) in &snapshot {
                if heat.contains_key(word_i) {
                    continue;
                }
                let Some(v_i) = cache.get(word_i) else { continue };
                let mut count = 0u32;
                for (word_j, _) in &snapshot {
                    if let Some(v_j) = cache.get(word_j) {
                        if dot(v_i, v_j) >= SIMILARITY_THRESHOLD {
                            count += 1;
                        }
                    }
                }
                heat.insert(word_i.clone(), heat_from_count(count));
            }

            // 3. 방금 계산한 heat을 반영한 (단어, heat) 목록으로 top-bar 추론 시도.
            let with_new_heat: Vec<(String, f32)> = snapshot
                .iter()
                .map(|(w, old)| (w.clone(), heat.get(w).copied().unwrap_or(*old)))
                .collect();
            let top_bar = engine.infer_top_bar(&with_new_heat).ok();

            let _ = results_tx.send(WorkerMsg::Recomputed { heat, top_bar });
            let _ = proxy.send_event(UserEvent::WorkerUpdate);
        }
    });

    (shared_committed, wake_tx, results_rx)
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}