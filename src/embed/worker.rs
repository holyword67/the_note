use std::collections::HashMap;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;

use winit::event_loop::EventLoopProxy;

use crate::db::{Db, StoredWordState};
use crate::UserEvent;

use super::{EmbedEngine, TopBarKeywords};

/// 이 코사인 유사도 이상이면 펄스가 전파됨.
const SIMILARITY_THRESHOLD: f32 = 0.7;
/// 커밋된 단어 자신이 받는 펄스 (매직넘버, 유일하게 남은 임의값).
const SELF_PULSE: f32 = 0.1;
/// 이웃이 받는 펄스 — "전파자가 받은 펄스의 1/10" (파생값, 별도로 정하지 않음).
const NEIGHBOR_PULSE: f32 = SELF_PULSE / 10.0;
/// 하루당 감쇠율. exp(-0.1 * 경과일수) → 약 30일에 95% 감쇠.
const DECAY_RATE_PER_DAY: f64 = 0.1;
/// 감쇠 적용된 값이 이 밑으로 떨어지면 그 문자열 전체를 제거.
const HEAT_REMOVE_THRESHOLD: f32 = 0.05;

pub enum WorkerMsg {
    Restored { committed_words: Vec<(String, f32)> },
    ModelReady,
    ModelLoadFailed(String),
    Recomputed {
        heat: HashMap<String, f32>,
        removed: Vec<String>,
        top_bar: Option<TopBarKeywords>,
    },
}

pub fn spawn(
    proxy: EventLoopProxy<UserEvent>,
) -> (
    Arc<Mutex<Vec<(String, f32)>>>,
    SyncSender<()>,
    Sender<(String, i64)>,
    Receiver<WorkerMsg>,
) {
    let shared_committed = Arc::new(Mutex::new(Vec::<(String, f32)>::new()));
    let (wake_tx, wake_rx) = sync_channel::<()>(1);
    let (new_items_tx, new_items_rx) = channel::<(String, i64)>();
    let (results_tx, results_rx) = sync_channel::<WorkerMsg>(8);

    let shared_for_thread = shared_committed.clone();

    thread::spawn(move || {
        let db = match Db::open_default() {
            Ok(db) => Some(db),
            Err(err) => {
                eprintln!("[db] 열기 실패, 영속성 없이 진행: {err}");
                None
            }
        };

        let mut word_states: HashMap<String, StoredWordState> =
            db.as_ref().and_then(|d| d.load_word_states().ok()).unwrap_or_default();
        let committed_rows: Vec<(String, i64)> =
            db.as_ref().and_then(|d| d.load_committed_items().ok()).unwrap_or_default();

        let now0 = chrono::Utc::now().timestamp();
        let restored: Vec<(String, f32)> = committed_rows
            .iter()
            .map(|(text, _)| {
                let heat = word_states
                    .get(text)
                    .map(|s| displayed_value(s.value, s.last_touch_at, now0))
                    .unwrap_or(0.0);
                (text.clone(), heat)
            })
            .collect();

        let _ = results_tx.send(WorkerMsg::Restored { committed_words: restored });
        let _ = proxy.send_event(UserEvent::WorkerUpdate);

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

        let mut cache: HashMap<String, Vec<f32>> =
            word_states.iter().map(|(k, v)| (k.clone(), v.embedding.clone())).collect();

        loop {
            if wake_rx.recv().is_err() {
                break;
            }

            // 새로 커밋된 인스턴스들을 순서대로 모으고, DB에도 유실 없이 기록.
            let mut new_commits: Vec<String> = Vec::new();
            while let Ok((text, committed_at)) = new_items_rx.try_recv() {
                if let Some(db) = &db {
                    if let Err(err) = db.insert_committed_item(&text, committed_at) {
                        eprintln!("[db] committed_item 저장 실패: {err}");
                    }
                }
                new_commits.push(text);
            }

            let snapshot = shared_for_thread.lock().expect("committed 뮤텍스 poison").clone();
            if snapshot.is_empty() {
                continue;
            }

            let now = chrono::Utc::now().timestamp();

            // (1) 새로 등장한 단어만 embed() (heavy, transformer forward)
            for word in &new_commits {
                if !cache.contains_key(word) {
                    match engine.embed(word) {
                        Ok(v) => {
                            cache.insert(word.clone(), v);
                        }
                        Err(err) => eprintln!("[embed] '{word}' 임베딩 실패: {err}"),
                    }
                }
            }

            // (2) 펄스 전파 — 커밋된 각 단어마다: 자기 자신(SELF_PULSE) + 유사도 0.7 이상인
            //     기존 아이템들(NEIGHBOR_PULSE)한테 1홉만. 관련 없는 아이템은 안 건드림.
            for word in &new_commits {
                let Some(v_new) = cache.get(word).cloned() else { continue };

                touch(&mut word_states, word, SELF_PULSE, now, &v_new);

                let neighbor_texts: Vec<String> = word_states
                    .keys()
                    .filter(|t| {
                        *t != word
                            && cache
                                .get(*t)
                                .map(|v| dot(&v_new, v) >= SIMILARITY_THRESHOLD)
                                .unwrap_or(false)
                    })
                    .cloned()
                    .collect();

                for neighbor in neighbor_texts {
                    let embedding = cache.get(&neighbor).cloned().unwrap_or_default();
                    touch(&mut word_states, &neighbor, NEIGHBOR_PULSE, now, &embedding);
                }
            }

            // (3) 감쇠 + 제거 판정 — 살아있는 전체를 훑되, 서로 비교 없이 각자 독립적으로.
            let mut heat: HashMap<String, f32> = HashMap::new();
            let mut removed: Vec<String> = Vec::new();
            for (text, state) in &word_states {
                let displayed = displayed_value(state.value, state.last_touch_at, now);
                if displayed < HEAT_REMOVE_THRESHOLD {
                    removed.push(text.clone());
                } else {
                    heat.insert(text.clone(), displayed);
                }
            }

            for word in &removed {
                word_states.remove(word);
                cache.remove(word);
                if let Some(db) = &db {
                    if let Err(err) = db.delete_word(word) {
                        eprintln!("[db] '{word}' 삭제 실패: {err}");
                    }
                }
            }

            if let Some(db) = &db {
                for word in &new_commits {
                    if removed.contains(word) {
                        continue;
                    }
                    if let Some(state) = word_states.get(word) {
                        if let Err(err) = db.upsert_word_state(state) {
                            eprintln!("[db] '{word}' 상태 저장 실패: {err}");
                        }
                    }
                }
            }

            // (4) top-bar 추론 — 제거된 애들은 빼고, 최신 heat 반영해서 시도.
            let with_new_heat: Vec<(String, f32)> = snapshot
                .iter()
                .filter(|(w, _)| !removed.contains(w))
                .map(|(w, old)| (w.clone(), heat.get(w).copied().unwrap_or(*old)))
                .collect();
            let top_bar = engine.infer_top_bar(&with_new_heat).ok();

            let _ = results_tx.send(WorkerMsg::Recomputed { heat, removed, top_bar });
            let _ = proxy.send_event(UserEvent::WorkerUpdate);
        }
    });

    (shared_committed, wake_tx, new_items_tx, results_rx)
}

/// value/last_touch_at 기준으로 "지금 이 순간" 실제로 보여줄 감쇠된 값.
fn displayed_value(value: f32, last_touch_at: i64, now: i64) -> f32 {
    let elapsed_days = (now - last_touch_at).max(0) as f64 / 86400.0;
    let decay = (-DECAY_RATE_PER_DAY * elapsed_days).exp();
    (value as f64 * decay) as f32
}

/// 아이템 하나에 펄스를 얹는다: 지금 실제 밝기 위에 1-(1-x)(1-pulse)로 합치고
/// (자연스러운 상한, 클램프 없음), value/last_touch_at을 그 결과로 갱신(시계 리셋).
fn touch(
    word_states: &mut HashMap<String, StoredWordState>,
    text: &str,
    pulse: f32,
    now: i64,
    embedding: &[f32],
) {
    let entry = word_states.entry(text.to_string()).or_insert_with(|| StoredWordState {
        text: text.to_string(),
        value: 0.0,
        last_touch_at: now,
        embedding: embedding.to_vec(),
    });

    let current = displayed_value(entry.value, entry.last_touch_at, now);
    let merged = 1.0 - (1.0 - current) * (1.0 - pulse);

    entry.value = merged;
    entry.last_touch_at = now;
    entry.embedding = embedding.to_vec();
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}