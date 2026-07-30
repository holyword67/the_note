use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use candle_core::{DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::qwen3::{Config, Model};
use tokenizers::Tokenizer;

use super::download::ModelFiles;

/// Qwen3-Embedding-0.6B 래퍼. "토큰 ID 시퀀스 → 정규화된 벡터"(문맥화, pooling)와
/// "텍스트 → raw embed_tokens 평균 벡터"(비문맥화, vocab 후보 풀이랑 같은 공간) 둘 다 책임진다.
///
/// 주의사항 (둘 다 실측으로 확인된 이슈, 우회 코드 있음):
/// 1. 체크포인트가 AutoModel(base 클래스)로 저장돼서 텐서 이름이 "model." 접두어 없음 →
///    로드 시점에 모든 텐서 키 앞에 "model."을 직접 붙여서 우회.
/// 2. qwen3::Model은 내부 KV 캐시가 있고 clear_kv_cache()가 module-private이라 외부에서
///    직접 리셋 불가 → 대신 "forward()를 한 번도 안 거친 깨끗한 템플릿"을 로드 시 1회만
///    만들어두고, embed_tokens_pooled() 호출마다 그걸 clone()해서 씀(Tensor가 Arc 기반이라
///    가중치 재복사 없음 + Qwen3RotaryEmbedding의 sin/cos 테이블 재계산도 회피됨 — candle
///    소스로 실측 확인함, Model::new()를 매번 부르면 이 테이블을 매번 처음부터 다시 계산).
pub struct Qwen3Embedder {
    /// forward()를 절대 안 부르는 깨끗한 템플릿. embed_tokens_pooled()마다 이걸 clone()해서
    /// 쓰고 버림 — 이러면 KV캐시가 항상 비어있는 상태로 시작하는 게 보장됨.
    template_model: Model,
    device: Device,
    /// (vocab_size, hidden_size) raw 임베딩 행렬, F32. VocabPool 빌드 + raw_word_vector용.
    embed_tokens: Tensor,
}

impl Qwen3Embedder {
    pub fn load(files: &ModelFiles, device: &Device) -> Result<Self> {
        let config = load_config(&files.config)?;

        // f64는 qwen3::Model::new 안에서 자체적으로 거부됨(소스 확인) → F32 고정.
        let dtype = DType::F32;

        // 체크포인트는 통째로 메모리에 로드(원래 dtype, 보통 bf16) →
        // "model." 접두어 붙이면서 F32로 한 번에 캐스팅.
        let raw = candle_core::safetensors::load(&files.weights, device)?;
        let prefixed: HashMap<String, Tensor> = raw
            .into_iter()
            .map(|(k, v)| -> candle_core::Result<(String, Tensor)> {
                Ok((format!("model.{k}"), v.to_dtype(dtype)?))
            })
            .collect::<candle_core::Result<_>>()?;

        let embed_tokens = prefixed
            .get("model.embed_tokens.weight")
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("model.embed_tokens.weight 텐서를 찾을 수 없음"))?;

        let vb = VarBuilder::from_tensors(prefixed, dtype, device);

        // 템플릿은 여기서 딱 한 번만 생성 — 이 인스턴스에는 절대 forward()를 부르지 않음.
        let template_model = Model::new(&config, vb)?;

        Ok(Self { template_model, device: device.clone(), embed_tokens })
    }

    /// vocab 후보 풀 빌드용 + raw 단어 벡터 계산용 원본 임베딩 행렬 접근자.
    pub fn embed_tokens_matrix(&self) -> &Tensor {
        &self.embed_tokens
    }

    /// 텍스트를 토큰화해서, 그 토큰들의 raw embed_tokens 행을 평균낸 벡터(정규화 안 됨).
    /// transformer를 안 거치므로 vocab 후보 풀(raw 공간)이랑 같은 공간에 있음.
    pub fn raw_word_vector(&self, tokenizer: &Tokenizer, text: &str) -> Result<Vec<f32>> {
        let encoding = tokenizer
            .encode(text, false) // 특수토큰(EOS 등) 없이 순수 내용 토큰만
            .map_err(|e| anyhow::anyhow!("토크나이즈 실패: {e}"))?;
        let ids = encoding.get_ids();
        anyhow::ensure!(!ids.is_empty(), "'{text}'가 빈 토큰 시퀀스로 토크나이즈됨");

        let hidden = self.embed_tokens.dims2()?.1;
        let mut sum = vec![0f32; hidden];
        for &id in ids {
            let row: Vec<f32> = self.embed_tokens.get(id as usize)?.to_vec1()?;
            for (s, r) in sum.iter_mut().zip(row.iter()) {
                *s += r;
            }
        }
        let n = ids.len() as f32;
        for s in sum.iter_mut() {
            *s /= n;
        }
        Ok(sum)
    }

    /// 토큰 ID 시퀀스 하나(배치=1, 패딩 없음) → L2 정규화된 임베딩 벡터.
    /// 마지막 토큰(tokenizer가 자동으로 붙인 EOS) 위치의 hidden state를 pooling한다
    /// (Qwen3-Embedding 공식 방식: last-token pooling + L2 정규화).
    pub fn embed_tokens_pooled(&self, token_ids: &[u32]) -> Result<Vec<f32>> {
        let seq_len = token_ids.len();
        anyhow::ensure!(seq_len > 0, "빈 토큰 시퀀스는 임베딩할 수 없음");

        // 템플릿은 forward()를 한 번도 안 거쳤으니 KV캐시가 항상 비어있음 → clone()만으로
        // Model::new() 재호출(rotary sin/cos 테이블 재계산 포함) 없이 안전하게 재사용 가능.
        let mut model = self.template_model.clone();

        let input = Tensor::new(token_ids, &self.device)?.unsqueeze(0)?; // (1, seq_len)
        let hidden = model.forward(&input, 0)?; // (1, seq_len, hidden_size)
        let last = hidden.narrow(1, seq_len - 1, 1)?.squeeze(1)?; // (1, hidden_size)

        let norm = last.sqr()?.sum_keepdim(1)?.sqrt()?; // (1, 1)
        let normalized = last.broadcast_div(&norm)?;

        Ok(normalized.squeeze(0)?.to_vec1::<f32>()?)
    }
}

fn load_config(path: &Path) -> Result<Config> {
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}