//! Local CPU embedding model so issue text never leaves the server.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::store::search::Meaning;
use anyhow::{Context as _, Error, ensure};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::{Encoding, Tokenizer, TruncationParams};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct Model(Arc<Loaded>);

struct Loaded {
    tokenizer: Tokenizer,
    /// Idle sessions, one per permit of `turns`, because `Session::run` needs `&mut`.
    sessions: Mutex<Vec<Session>>,
    turns: Arc<Semaphore>,
}

/// Max input tokens (~2,000 characters); truncating skips trailing logs and bounds CPU latency.
const TOKENS: usize = 512;

/// Truncated embedding dimension matching `passage_vectors` (Matryoshka prefix).
const KEPT: usize = 384;

/// ONNX Runtime build that `scripts/model` puts beside the model.
/// Pinned below 1.29, the first that reports to Microsoft.
const RUNTIME: &str = "libonnxruntime.so.1.28.3";

impl Model {
    /// Model tag stored beside vectors because different models are incomparable; update with `scripts/model`.
    pub const NAME: &'static str = "mdbr-leaf-mt-int8-512";

    /// Max concurrent inference tasks; reserves CPU capacity for HTTP handlers.
    pub const AT_ONCE: usize = 4;

    /// Succeeds at most once per process: ONNX Runtime allows one environment.
    pub fn load(files: &Path) -> anyhow::Result<Self> {
        let runtime = files.join(RUNTIME);
        ensure!(runtime.is_file(), "{} is missing", runtime.display());
        let environment = ort::init_from(runtime)?.build()?;
        let graph = files.join("model_quantized.onnx");
        let sessions: ort::Result<_> = (0..Self::AT_ONCE)
            .map(|_| session(&environment, &graph))
            .collect();

        let mut tokenizer =
            Tokenizer::from_file(files.join("tokenizer.json")).map_err(Error::msg)?;
        tokenizer.with_padding(None);
        let truncation = TruncationParams {
            max_length: TOKENS,
            ..TruncationParams::default()
        };
        tokenizer
            .with_truncation(Some(truncation))
            .map_err(Error::msg)?;
        Ok(Self(Arc::new(Loaded {
            tokenizer,
            sessions: Mutex::new(sessions.context("loading model_quantized.onnx")?),
            turns: Arc::new(Semaphore::new(Self::AT_ONCE)),
        })))
    }

    pub async fn read(&self, text: String) -> anyhow::Result<Meaning> {
        let turn = self.0.turns.clone().acquire_owned().await?;
        let loaded = self.0.clone();
        let vector = tokio::task::spawn_blocking(move || {
            // Held here because a caller that stops waiting does not stop this thread.
            let _turn = turn;
            loaded.read(&text)
        });
        Ok(Meaning {
            model: Self::NAME,
            vector: vector.await.context("the thread of the model")??,
        })
    }
}

/// One thread per session: more contend heavily on busy hosts, and `Model::AT_ONCE` sets the load.
fn session(environment: &Environment, graph: &Path) -> ort::Result<Session> {
    Session::builder(environment)?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        .commit_from_file(graph)
}

impl Loaded {
    fn read(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let tokens = self.tokenizer.encode_fast(text, true).map_err(Error::msg)?;
        // Never empty, unless `embed` panicked as often as there are turns.
        let taken = self.idle().pop();
        let mut session = taken.context("no session of the model is left")?;
        let vector = embed(&mut session, &tokens);
        self.idle().push(session);
        vector
    }

    fn idle(&self) -> MutexGuard<'_, Vec<Session>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One unpadded text at a time: padded batches are 3 times slower on one thread and change the vectors.
fn embed(session: &mut Session, tokens: &Encoding) -> anyhow::Result<Vec<f32>> {
    let input = |ids: &[u32]| {
        let ids: Vec<i64> = ids.iter().copied().map(i64::from).collect();
        Tensor::from_array(([1, ids.len()], ids))
    };
    let made = session.run(ort::inputs! {
        "input_ids" => input(tokens.get_ids())?,
        "attention_mask" => input(tokens.get_attention_mask())?,
        "token_type_ids" => input(tokens.get_type_ids())?,
    })?;
    // The graph already pools the tokens and applies the model's dense layer.
    let (_, whole) = made["sentence_embedding"].try_extract_tensor::<f32>()?;
    let kept = whole
        .get(..KEPT)
        .context("the vector of the model is too short")?;
    let length = kept.iter().map(|x| x * x).sum::<f32>().sqrt();
    Ok(kept.iter().map(|x| x / length).collect())
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;
    use std::time::Duration;

    use futures_util::future::join_all;

    use super::*;

    fn model() -> Model {
        static MODEL: OnceLock<Model> = OnceLock::new();
        let files = concat!(env!("CARGO_MANIFEST_DIR"), "/../../.model");
        let load = || Model::load(Path::new(files)).expect("run scripts/setup");
        MODEL.get_or_init(load).clone()
    }

    async fn vector(text: &str) -> Vec<f32> {
        model().read(text.to_owned()).await.unwrap().vector
    }

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn a_missing_runtime_is_an_error() {
        let error = Model::load(Path::new("/nonexistent")).err().unwrap();
        assert!(error.to_string().contains(RUNTIME), "{error}");
    }

    #[tokio::test]
    async fn every_text_gets_a_unit_vector() {
        let long = "The login fails after a deploy. ".repeat(200);
        for text in ["", " ", "?!… --- ...", "🦀", "login", &long] {
            let vector = vector(text).await;
            assert_eq!(vector.len(), KEPT, "{text:.20}");
            let length = cosine(&vector, &vector).sqrt();
            assert!((length - 1.0).abs() < 1e-5, "{text:.20}: {length}");
        }
    }

    #[tokio::test]
    async fn reads_512_tokens_and_no_more() {
        // One token per word, and two that mark the ends.
        let text = |words: usize, last: &str| "the ".repeat(words - 1) + last;
        assert_ne!(
            vector(&text(510, "the")).await,
            vector(&text(510, "banana")).await
        );
        assert_eq!(
            vector(&text(511, "the")).await,
            vector(&text(511, "banana")).await
        );
    }

    #[tokio::test]
    async fn near_meanings_are_closer() {
        let expired = vector("password reset link expired").await;
        let near = cosine(&expired, &vector("cannot sign in after reset").await);
        let far = cosine(&expired, &vector("kanban board column drag").await);
        assert!(near - far >= 0.20, "{near} and {far}");
    }

    fn texts() -> impl Iterator<Item = String> {
        (0..12).map(|n| format!("Issue {n} fails. ").repeat(n + 1))
    }

    #[tokio::test]
    async fn concurrent_reads_do_not_mix() {
        let model = model();
        let mut alone = Vec::new();
        for text in texts() {
            alone.push(model.read(text).await.unwrap().vector);
        }
        let together = join_all(texts().map(|text| model.read(text))).await;
        let together: Vec<_> = together
            .into_iter()
            .map(|read| read.unwrap().vector)
            .collect();
        assert_eq!(alone, together);

        // Which session a read takes is up to timing, so also ask each one.
        let loaded = &model.0;
        let every = u32::try_from(Model::AT_ONCE).unwrap();
        let _turns = loaded.turns.acquire_many(every).await.unwrap();
        let mut sessions = loaded.sessions.lock().unwrap();
        assert_eq!(sessions.len(), Model::AT_ONCE);
        let tokens = loaded.tokenizer.encode_fast(texts().last().unwrap(), true);
        let tokens = tokens.unwrap();
        for session in sessions.iter_mut() {
            assert_eq!(&embed(session, &tokens).unwrap(), alone.last().unwrap());
        }
    }

    #[tokio::test]
    async fn an_abandoned_read_keeps_its_turn() {
        let model = model();
        let reads = join_all(texts().map(|text| model.read(text)));
        let abandoned = tokio::time::timeout(Duration::ZERO, reads).await;
        assert!(abandoned.is_err());
        join_all(texts().map(|text| model.read(text))).await;
    }
}
