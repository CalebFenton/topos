//! Local CPU embedding model so issue text never leaves the server.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Context as _, Error, ensure};
use candle_core::{D, DType, Device, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::bert::{BertModel, Config};
use tokenizers::{Tokenizer, TruncationParams};
use tokio::sync::Semaphore;
use topos_store::search::Meaning;

#[derive(Clone)]
pub struct Model(Arc<Loaded>);

struct Loaded {
    tokenizer: Tokenizer,
    bert: BertModel,
    /// Projection matrix from BERT hidden states to the comparison space.
    dense: Tensor,
    turns: Semaphore,
}

/// Max input tokens (~1,000 characters); truncating skips trailing logs and bounds CPU latency.
const TOKENS: usize = 256;

/// Truncated embedding dimension matching `issue_vectors` (Matryoshka prefix).
const KEPT: usize = 384;

impl Model {
    /// Model tag stored beside vectors because different models are incomparable; update with `scripts/model`.
    pub const NAME: &'static str = "mdbr-leaf-mt";

    /// Max concurrent inference tasks; reserves CPU capacity for HTTP handlers.
    pub const AT_ONCE: usize = 4;

    pub fn load(files: &Path) -> anyhow::Result<Self> {
        // candle reads thread count only from the env; >1 rayon thread contends heavily on busy hosts.
        ensure!(
            candle_core::utils::get_num_threads() == 1,
            "Set RAYON_NUM_THREADS=1. Without it the model takes the whole machine."
        );
        let read = |name: &str| {
            let path = files.join(name);
            std::fs::read(&path).with_context(|| format!("reading {}", path.display()))
        };
        let tensors = |name: &str| -> anyhow::Result<VarBuilder<'static>> {
            let made = VarBuilder::from_buffered_safetensors(read(name)?, DType::F32, &Device::Cpu);
            Ok(made?)
        };
        let config: Config = serde_json::from_slice(&read("config.json")?)?;
        let mut tokenizer = Tokenizer::from_bytes(read("tokenizer.json")?).map_err(Error::msg)?;
        tokenizer.with_padding(None);
        let truncation = TruncationParams {
            max_length: TOKENS,
            ..TruncationParams::default()
        };
        tokenizer
            .with_truncation(Some(truncation))
            .map_err(Error::msg)?;
        let whole =
            tensors("dense.safetensors")?.get((1024, config.hidden_size), "linear.weight")?;
        Ok(Self(Arc::new(Loaded {
            tokenizer,
            bert: BertModel::load(tensors("model.safetensors")?, &config)?,
            dense: whole.narrow(0, 0, KEPT)?.t()?.contiguous()?,
            turns: Semaphore::new(Self::AT_ONCE),
        })))
    }

    /// # Panics
    /// Panics if tokenization or CPU inference fails.
    pub async fn read(&self, text: String) -> Meaning {
        let _turn = self.0.turns.acquire().await.expect("it is never closed");
        let loaded = self.0.clone();
        let vector = tokio::task::spawn_blocking(move || loaded.read(&text)).await;
        Meaning {
            model: Self::NAME,
            vector: vector.expect("no panic").expect("a text"),
        }
    }
}

impl Loaded {
    fn read(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let tokens = self.tokenizer.encode_fast(text, true).map_err(Error::msg)?;
        let tokens = Tensor::new(tokens.get_ids(), &Device::Cpu)?.unsqueeze(0)?;
        let states = self.bert.forward(&tokens, &tokens.zeros_like()?, None)?;
        let mean = states.mean(1)?.matmul(&self.dense)?;
        let length = mean.sqr()?.sum_keepdim(D::Minus1)?.sqrt()?;
        Ok(mean.broadcast_div(&length)?.squeeze(0)?.to_vec1()?)
    }
}
