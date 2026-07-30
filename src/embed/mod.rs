mod download;
mod model;
mod vocab;
pub mod worker;

use std::collections::HashSet;

use anyhow::Result;
use candle_core::Device;
use tokenizers::Tokenizer;

pub use download::ModelFiles;
pub use vocab::VocabEntry;

/// 상단 바에 띄울 5개 키워드: heat 상위 3개 + 그 벡터 평균과 가장 가까운 1개 +
/// 그 반대 방향 1개.
pub struct TopBarKeywords {
    pub top3: Vec<String>,
    /// [4번째(평균과 가장 가까움), 5번째(4번째의 반대 방향)]
    pub inferred: Vec<String>,
}

/// 텍스트 하나 → 정규화된 임베딩 벡터. 무거운 로딩(다운로드+가중치 파싱+vocab 스캔)은
/// load()에서 1회만 하고, 이후 embed()/infer_top_bar()는 커밋 이벤트에서만 호출될 예정.
pub struct EmbedEngine {
    model: model::Qwen3Embedder,
    tokenizer: Tokenizer,
    vocab: vocab::VocabPool,
}

impl EmbedEngine {
    pub fn load() -> Result<Self> {
        // GPU 경로 폐기 확정 (CUDA 13.x 빌드 취약성 + 이 워크로드 특성상 이득 없음) — CPU 고정.
        let device = Device::Cpu;

        let files = download::fetch()?;

        let tokenizer = Tokenizer::from_file(&files.tokenizer)
            .map_err(|e| anyhow::anyhow!("tokenizer 로드 실패: {e}"))?;

        let model = model::Qwen3Embedder::load(&files, &device)?;

        let vocab = vocab::VocabPool::build(model.embed_tokens_matrix(), &tokenizer)?;
        eprintln!("[embed] vocab pool: {} candidates", vocab.len());

        Ok(Self { model, tokenizer, vocab })
    }

    /// 텍스트 → L2 정규화된 임베딩 벡터 (Vec<f32>). transformer를 거친 문맥화 벡터.
    pub fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let encoding = self
            .tokenizer
            .encode(text, true) // tokenizer.json에 반영된 EOS 자동 추가 적용
            .map_err(|e| anyhow::anyhow!("토크나이즈 실패: {e}"))?;

        self.model.embed_tokens_pooled(encoding.get_ids())
    }

    /// heat 상위 3개 + 그 벡터 평균에 가장 가까운 1개 + 그 반대 방향 1개.
    /// raw embed_tokens 공간에서 계산 (transformer 안 거침).
    pub fn infer_top_bar(&self, committed_words: &[(String, f32)]) -> Result<TopBarKeywords> {
        let mut sorted: Vec<&(String, f32)> = committed_words.iter().collect();
        sorted.sort_by(|a, b| b.1.total_cmp(&a.1));

        // 같은 단어가 여러 번 커밋되면 heat이 같아서 top3에 중복으로 뽑히던 문제 수정 —
        // 정렬 순서(heat 높은 순)는 유지한 채 "서로 다른 단어"만 골라 3개 채움.
        let mut seen: HashSet<&str> = HashSet::new();
        let mut top3: Vec<String> = Vec::new();
        for (w, _) in &sorted {
            if seen.insert(w.as_str()) {
                top3.push(w.clone());
                if top3.len() == 3 {
                    break;
                }
            }
        }

        anyhow::ensure!(
            top3.len() == 3,
            "top3 계산을 위해 최소 3개의 서로 다른 커밋된 단어가 필요함"
        );

        let vectors: Vec<Vec<f32>> = top3
            .iter()
            .map(|w| self.model.raw_word_vector(&self.tokenizer, w))
            .collect::<Result<_>>()?;

        let hidden = vectors[0].len();
        let mut avg = vec![0f32; hidden];
        for v in &vectors {
            for (a, x) in avg.iter_mut().zip(v.iter()) {
                *a += x;
            }
        }
        for a in avg.iter_mut() {
            *a /= vectors.len() as f32;
        }
        let avg_norm: f32 = avg.iter().map(|x| x * x).sum::<f32>().sqrt();
        anyhow::ensure!(avg_norm > 0.0, "top3 평균 벡터가 0벡터임");
        let avg_normalized: Vec<f32> = avg.iter().map(|x| x / avg_norm).collect();

        // 단어 전체 문자열이 아니라, top3를 이루는 서브토큰 id 전부를 제외 목록으로 삼음
        // ("코딩" → "코"/"딩" 조각까지 정확히 걸러내기 위함, 실측으로 발견된 이슈 수정).
        let mut exclude_ids: HashSet<u32> = HashSet::new();
        for w in &top3 {
            let ids = self
                .tokenizer
                .encode(w.as_str(), false)
                .map_err(|e| anyhow::anyhow!("토크나이즈 실패: {e}"))?;
            exclude_ids.extend(ids.get_ids().iter().copied());
        }

        let fourth = self
            .vocab
            .nearest(&avg_normalized, &exclude_ids)
            .ok_or_else(|| anyhow::anyhow!("가까운 후보를 찾지 못함"))?;

        // 5번째 찾을 때 4번째 자기 자신도 방어적으로 같이 제외(이론상 안 뽑히지만 혹시 몰라서).
        let mut exclude_ids_for_fifth = exclude_ids.clone();
        exclude_ids_for_fifth.insert(fourth.token_id);
        let fifth = self
            .vocab
            .farthest(&fourth.normalized, &exclude_ids_for_fifth)
            .ok_or_else(|| anyhow::anyhow!("반대 방향 후보를 찾지 못함"))?;

        Ok(TopBarKeywords {
            top3,
            inferred: vec![fourth.text.trim().to_string(), fifth.text.trim().to_string()],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_embeds() {
        let engine = EmbedEngine::load().expect("모델 로드 실패");
        let v = engine.embed("첫 번째 테스트 문장").expect("임베딩 실패");

        println!("dim = {}", v.len());
        println!("first 5 = {:?}", &v[..5.min(v.len())]);

        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        println!("L2 norm = {norm}");

        assert!(!v.is_empty());
    }

    #[test]
    fn infers_top_bar_keywords() {
        let engine = EmbedEngine::load().expect("모델 로드 실패");
        let committed = vec![
            ("커피".to_string(), 0.9),
            ("코딩".to_string(), 0.8),
            ("새벽".to_string(), 0.7),
            ("잠".to_string(), 0.1),
        ];

        let result = engine.infer_top_bar(&committed).expect("추론 실패");
        println!("top3 = {:?}", result.top3);
        println!("inferred(4th, 5th) = {:?}", result.inferred);

        assert_eq!(result.top3.len(), 3);
        assert_eq!(result.inferred.len(), 2);
    }
}