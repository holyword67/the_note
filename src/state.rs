use std::collections::HashMap;

use crate::text::heat_from_count;

pub struct AppState {
    pub input_buffer: String,
    // IME 조합 중인(아직 확정 안 된) 텍스트. 커밋되기 전까진 word_counts/누적 텍스트에 관여하지 않음.
    pub preedit: String,
    pub word_counts: HashMap<String, u32>,
    // 세션 시작부터 지금까지 커밋된 모든 단어. 하나의 흐르는 텍스트로 렌더링됨(줄 구분 없음).
    pub committed_words: Vec<(String, f32)>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            input_buffer: String::new(),
            preedit: String::new(),
            word_counts: HashMap::new(),
            committed_words: Vec::new(),
        }
    }

    /// 표시용 텍스트: 확정된 버퍼 + 지금 조합 중인 글자
    pub fn display_text(&self) -> String {
        format!("{}{}", self.input_buffer, self.preedit)
    }

    fn commit_word(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        *self.word_counts.entry(word.to_string()).or_insert(0) += 1;
    }

    pub fn on_space(&mut self) {
        self.input_buffer.push(' ');
        let trimmed = self.input_buffer.trim_end_matches(' ');
        if let Some(last_word) = trimmed.rsplit(' ').next() {
            let owned = last_word.to_string();
            self.commit_word(&owned);
        }
    }

    pub fn on_enter(&mut self) {
        // 스페이스 없이 엔터를 친 경우, 마지막 단어를 지금 확정
        if !self.input_buffer.ends_with(' ') {
            if let Some(last_word) = self.input_buffer.rsplit(' ').next() {
                let owned = last_word.to_string();
                self.commit_word(&owned);
            }
        }

        let words: Vec<(String, f32)> = self
            .input_buffer
            .split_whitespace()
            .map(|w| {
                let count = *self.word_counts.get(w).unwrap_or(&1);
                (w.to_string(), heat_from_count(count))
            })
            .collect();

        self.committed_words.extend(words);
        self.input_buffer.clear();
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