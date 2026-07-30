use std::path::PathBuf;

use anyhow::Result;
use hf_hub::HFClientSync;

const OWNER: &str = "Qwen";
const NAME: &str = "Qwen3-Embedding-0.6B";

/// 로컬 캐시(또는 새로 받은) 모델 파일 경로 모음.
pub struct ModelFiles {
    pub config: PathBuf,
    pub tokenizer: PathBuf,
    pub weights: PathBuf,
}

/// hf-hub 캐시에서 필요한 3개 파일을 확보한다. 캐시에 이미 있으면 다운로드 없이
/// 캐시 경로만 반환하고, 없으면 그 자리에서 다운로드한다
/// (블로킹, 최초 1회만 느림 — model.safetensors가 약 1.2GB).
pub fn fetch() -> Result<ModelFiles> {
    let client = HFClientSync::new()?;
    let repo = client.model(OWNER, NAME);

    let config = repo.download_file().filename("config.json").send()?;
    let tokenizer = repo.download_file().filename("tokenizer.json").send()?;
    let weights = repo.download_file().filename("model.safetensors").send()?;

    Ok(ModelFiles { config, tokenizer, weights })
}