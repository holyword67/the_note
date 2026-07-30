use std::collections::{HashMap, HashSet};

use crate::text::heat_from_count;

pub struct AppState {
    pub input_buffer: String,
    // IME 조합 중인(아직 확정 안 된) 텍스트. 커밋되기 전까진 committed_words/heat 계산에 관여하지 않음.
    pub preedit: String,
    // 커밋된 아이템들. 각 아이템은 (원문 문자열, 글자별 heat) 쌍.
    // heat은 고정값이 아니라 recompute_heat()이 호출될 때마다 전체 아이템 기준으로 다시 계산됨
    // (예전 아이템도 새 입력에 반응해서 같이 갱신됨).
    pub committed_words: Vec<(String, Vec<f32>)>,
}

impl AppState {
    pub fn new() -> Self {
        Self { input_buffer: String::new(), preedit: String::new(), committed_words: Vec::new() }
    }

    /// 표시용 텍스트: 확정된 버퍼 + 지금 조합 중인 글자
    pub fn display_text(&self) -> String {
        format!("{}{}", self.input_buffer, self.preedit)
    }

    /// 커밋된 아이템 전체를 훑어서 글자별 heat을 다시 계산.
    /// heat 기준: 그 글자가 등장한 "서로 다른 아이템 개수"에 비례 (자기 자신 포함, 같은
    /// 아이템 내 중복 등장은 1로 침).
    fn recompute_heat(&mut self) {
        let mut item_count: HashMap<char, u32> = HashMap::new();
        for (word, _) in &self.committed_words {
            let unique_chars: HashSet<char> = word.chars().collect();
            for ch in unique_chars {
                *item_count.entry(ch).or_insert(0) += 1;
            }
        }

        for (word, heats) in &mut self.committed_words {
            *heats = word
                .chars()
                .map(|ch| heat_from_count(*item_count.get(&ch).unwrap_or(&1)))
                .collect();
        }
    }

    pub fn on_space(&mut self) {
        self.input_buffer.push(' ');
        // 지금 구조상 committed_words 자체는 안 바뀌지만, 합의한 트리거 지점이라 호출해 둠.
        self.recompute_heat();
    }

    pub fn on_enter(&mut self) {
        let words: Vec<(String, Vec<f32>)> = self
            .input_buffer
            .split_whitespace()
            .map(|w| (w.to_string(), Vec::new())) // heat은 recompute_heat()이 바로 채움
            .collect();

        self.committed_words.extend(words);
        self.input_buffer.clear();
        self.recompute_heat();
    }

    pub fn on_backspace(&mut self) {
        self.input_buffer.pop();
    }

    pub fn on_char(&mut self, ch: char) {
        if !ch.is_control() {
            self.input_buffer.push(ch);
        }
    }
}