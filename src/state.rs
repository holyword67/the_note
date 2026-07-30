/// 상단 키워드 바 상태. 모델 로딩 중이거나 top3 계산에 필요한 최소 커밋 개수(3개)가
/// 아직 안 모였으면 Placeholder, 워커 스레드가 계산을 끝내서 결과가 오면 Ready.
pub enum TopBarState {
    Placeholder,
    Ready { top3: [String; 3], inferred: [String; 2] },
}

/// 아이템/강조의 단위는 "스페이스로 구분된 토큰" 하나로 고정 — 글자 단위나 문장 단위로
/// 쪼개지 않음.
pub struct AppState {
    pub input_buffer: String,
    // IME 조합 중인(아직 확정 안 된) 텍스트. 커밋되기 전까진 committed_words/heat 계산에 관여하지 않음.
    pub preedit: String,
    // 커밋된 아이템들. (원문 문자열, heat) 쌍. heat은 이제 워커 스레드가 비동기로 계산해서
    // 채워줌(문맥화 임베딩 코사인 유사도 기준, embed::worker 참고) — 여기선 그냥 보관만.
    pub committed_words: Vec<(String, f32)>,
    // 상단 키워드 바에 표시할 상태. 워커 스레드가 비동기로 채워줌(main.rs의 user_event에서 갱신).
    pub top_bar: TopBarState,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            input_buffer: String::new(),
            preedit: String::new(),
            committed_words: Vec::new(),
            top_bar: TopBarState::Placeholder,
        }
    }

    /// 표시용 텍스트: 확정된 버퍼 + 지금 조합 중인 글자
    pub fn display_text(&self) -> String {
        format!("{}{}", self.input_buffer, self.preedit)
    }

    pub fn on_space(&mut self) {
        self.input_buffer.push(' ');
    }

    /// 새로 커밋된 단어들을 반환 — 호출자(main.rs)가 워커한테 넘겨서
    /// DB에 개별 인스턴스로 기록하게 함(committed_items 테이블).
    pub fn on_enter(&mut self) -> Vec<String> {
        let new_words: Vec<String> =
            self.input_buffer.split_whitespace().map(|w| w.to_string()).collect();

        self.committed_words.extend(new_words.iter().cloned().map(|w| (w, 0.0)));
        self.input_buffer.clear();
        new_words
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