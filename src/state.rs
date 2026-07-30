use std::collections::HashMap;

use crate::text::heat_from_count;

/// 아이템/강조의 단위는 "스페이스로 구분된 토큰" 하나로 고정 — 글자 단위나 문장 단위로
/// 쪼개지 않음. Phase 2(임베딩)에서도 이 단위 그대로 벡터화할 예정.
pub struct AppState {
    pub input_buffer: String,
    // IME 조합 중인(아직 확정 안 된) 텍스트. 커밋되기 전까진 committed_words/heat 계산에 관여하지 않음.
    pub preedit: String,
    // 커밋된 아이템들. (원문 문자열, heat) 쌍. heat은 고정값이 아니라 recompute_heat()이
    // 호출될 때마다 전체 아이템 기준으로 다시 계산됨(예전 아이템도 새 입력에 반응해서 갱신됨).
    pub committed_words: Vec<(String, f32)>,
}

impl AppState {
    pub fn new() -> Self {
        Self { input_buffer: String::new(), preedit: String::new(), committed_words: Vec::new() }
    }

    /// 표시용 텍스트: 확정된 버퍼 + 지금 조합 중인 글자
    pub fn display_text(&self) -> String {
        format!("{}{}", self.input_buffer, self.preedit)
    }

    /// 커밋된 아이템 전체를 훑어서 heat을 다시 계산.
    /// 매칭 단위: "완전히 같은 문자열"(스페이스로 구분된 아이템 통째) — 글자 단위 아님.
    fn recompute_heat(&mut self) {
        let mut counts: HashMap<String, u32> = HashMap::new();
        for (word, _) in &self.committed_words {
            *counts.entry(word.clone()).or_insert(0) += 1;
        }

        for (word, heat) in self.committed_words.iter_mut() {
            *heat = heat_from_count(*counts.get(word).unwrap_or(&1));
        }
    }

    pub fn on_space(&mut self) {
        self.input_buffer.push(' ');
        self.recompute_heat();
    }

    pub fn on_enter(&mut self) {
        let new_words: Vec<(String, f32)> =
            self.input_buffer.split_whitespace().map(|w| (w.to_string(), 0.0)).collect();

        self.committed_words.extend(new_words);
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