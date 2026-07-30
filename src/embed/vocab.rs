use std::collections::HashSet;

use anyhow::Result;
use candle_core::Tensor;
use tokenizers::Tokenizer;

/// vocab 후보 하나: 토큰 id + 디코딩된 문자열 + L2 정규화된 raw 임베딩
/// (embed_tokens 룩업 그대로, transformer 미통과).
pub struct VocabEntry {
    pub token_id: u32,
    pub text: String,
    pub normalized: Vec<f32>,
}

/// embed_tokens 전체 행렬에서 "문자가 하나라도 있는" 토큰만 걸러 미리 정규화해둔 후보 풀.
/// 앱 로드 시 1회만 만들고 재사용 — vocab 전체 스캔을 커밋마다 반복하지 않기 위함.
pub struct VocabPool {
    entries: Vec<VocabEntry>,
}

impl VocabPool {
    /// embed_tokens: (vocab_size, hidden_size) raw 임베딩 행렬(F32).
    /// 필터: skip_special_tokens=true로 디코딩한 결과에 문자(is_alphanumeric, 언어 무관)가
    /// 하나도 없는 토큰(특수토큰, 공백/기호 파편 등)은 제외.
    pub fn build(embed_tokens: &Tensor, tokenizer: &Tokenizer) -> Result<Self> {
        // 여기서만 잠깐 전체를 Vec<Vec<f32>>로 복사(필터링 끝나면 지역변수라 해제됨,
        // 최종적으로 남는 건 필터를 통과한 entries뿐).
        let raw_rows: Vec<Vec<f32>> = embed_tokens.to_vec2()?;

        let mut entries = Vec::new();
        for (token_id, raw) in raw_rows.into_iter().enumerate() {
            let token_id = token_id as u32;
            let text = match tokenizer.decode(&[token_id], true) {
                Ok(t) => t,
                Err(_) => continue,
            };
            if !text.chars().any(|c| c.is_alphanumeric()) {
                continue;
            }

            let norm: f32 = raw.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm == 0.0 {
                continue;
            }
            let normalized: Vec<f32> = raw.iter().map(|x| x / norm).collect();

            entries.push(VocabEntry { token_id, text, normalized });
        }

        Ok(Self { entries })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// query(정규화된 벡터)와 코사인 유사도가 가장 높은 후보.
    /// exclude_ids에 있는 토큰 id는 제외 — 단어 전체가 아니라 서브토큰 단위 제외라서
    /// "코딩"을 이루는 "코"/"딩" 조각까지 정확히 걸러냄.
    pub fn nearest(&self, query: &[f32], exclude_ids: &HashSet<u32>) -> Option<&VocabEntry> {
        self.entries
            .iter()
            .filter(|e| !exclude_ids.contains(&e.token_id))
            .max_by(|a, b| dot(query, &a.normalized).total_cmp(&dot(query, &b.normalized)))
    }

    /// query와 코사인 유사도가 가장 낮은(반대 방향) 후보. exclude_ids 규칙은 nearest와 동일.
    pub fn farthest(&self, query: &[f32], exclude_ids: &HashSet<u32>) -> Option<&VocabEntry> {
        self.entries
            .iter()
            .filter(|e| !exclude_ids.contains(&e.token_id))
            .min_by(|a, b| dot(query, &a.normalized).total_cmp(&dot(query, &b.normalized)))
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}