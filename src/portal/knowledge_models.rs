//! Optional loopback services. No credentials, proxy, redirects, or model downloads.
use anyhow::{Context, Result, ensure};
use reqwest::Client;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::Semaphore;

pub(super) const MAX_VECTORS: usize = 128;
const MAX_DIMENSIONS: usize = 768;
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
static SLOTS: Semaphore = Semaphore::const_new(4);

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Options {
    pub embedding: Option<Model>,
    pub reranker: Option<Model>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    port: u16,
    name: String,
}

impl Options {
    pub fn validate(&self) -> Result<()> {
        for model in self.embedding.iter().chain(self.reranker.iter()) {
            ensure!(
                model.port > 1023
                    && !model.name.trim().is_empty()
                    && model.name.len() <= 128
                    && !model.name.chars().any(char::is_control),
                "Enter a loopback port above 1023 and a valid model name."
            );
        }
        Ok(())
    }
}
impl Model {
    pub fn identity(&self) -> String {
        format!("{}:{}", self.port, self.name)
    }
}

async fn post<T: DeserializeOwned>(model: &Model, route: &str, body: Value) -> Result<T> {
    let _slot = SLOTS.try_acquire().context("Local model is busy.")?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_millis(600))
        .timeout(Duration::from_secs(4))
        .build()?;
    let mut response = client
        .post(format!("http://127.0.0.1:{}/v1/{route}", model.port))
        .json(&body)
        .send()
        .await?
        .error_for_status()?;
    ensure!(
        response
            .content_length()
            .is_none_or(|len| len <= MAX_RESPONSE as u64),
        "Local model response is too large."
    );
    let mut result = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            result.len().saturating_add(chunk.len()) <= MAX_RESPONSE,
            "Local model response is too large."
        );
        result.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&result)?)
}

#[derive(Deserialize)]
struct Embeddings {
    data: Vec<Embedding>,
}
#[derive(Deserialize)]
struct Embedding {
    index: usize,
    embedding: Vec<f32>,
}

fn normalized(vector: &mut [f32]) -> Result<()> {
    let norm = vector
        .iter()
        .map(|v| (*v as f64).powi(2))
        .sum::<f64>()
        .sqrt();
    ensure!(norm.is_finite() && norm > 0.0, "Invalid embedding vector.");
    vector
        .iter_mut()
        .for_each(|v| *v = (*v as f64 / norm) as f32);
    Ok(())
}

pub(super) async fn embed(model: &Model, texts: &[&str]) -> Result<Vec<Vec<f32>>> {
    ensure!(
        !texts.is_empty() && texts.len() <= MAX_VECTORS,
        "Invalid embedding batch size."
    );
    let mut result: Embeddings = post(
        model,
        "embeddings",
        json!({"model":model.name,"input":texts}),
    )
    .await?;
    ensure!(result.data.len() == texts.len(), "Incomplete embeddings.");
    result.data.sort_by_key(|row| row.index);
    let width = result.data[0].embedding.len();
    ensure!(
        (1..=MAX_DIMENSIONS).contains(&width),
        "Unsupported embedding dimensions."
    );
    let mut vectors = Vec::with_capacity(texts.len());
    for (
        i,
        Embedding {
            index,
            mut embedding,
        },
    ) in result.data.into_iter().enumerate()
    {
        ensure!(
            index == i && embedding.len() == width,
            "Inconsistent embeddings."
        );
        normalized(&mut embedding)?;
        vectors.push(embedding);
    }
    Ok(vectors)
}

pub(super) fn cosine(candidate: &[u8], query: &[f32]) -> Option<f32> {
    let (values, remaining) = candidate.as_chunks::<4>();
    if !remaining.is_empty() || values.len() != query.len() {
        return None;
    }
    let score: f32 = values
        .iter()
        .zip(query)
        .map(|(bytes, q)| f32::from_le_bytes(*bytes) * q)
        .sum();
    score.is_finite().then_some(score)
}

#[derive(Deserialize)]
struct Ranking {
    results: Vec<Rank>,
}
#[derive(Deserialize)]
struct Rank {
    index: usize,
    relevance_score: f64,
}

pub(super) async fn rerank(model: &Model, query: &str, documents: &[&str]) -> Result<Vec<usize>> {
    ensure!(
        (2..=8).contains(&documents.len()),
        "Invalid reranking candidate count."
    );
    let mut response: Ranking = post(
        model,
        "rerank",
        json!({
            "model":model.name,"query":query,"documents":documents,"top_n":documents.len()
        }),
    )
    .await?;
    ensure!(
        response.results.len() == documents.len(),
        "Incomplete reranking."
    );
    let mut seen = vec![false; documents.len()];
    for row in &response.results {
        ensure!(
            row.relevance_score.is_finite()
                && seen
                    .get_mut(row.index)
                    .is_some_and(|seen| !std::mem::replace(seen, true)),
            "Invalid reranking order."
        );
    }
    response.results.sort_by(|a, b| {
        b.relevance_score
            .total_cmp(&a.relevance_score)
            .then(a.index.cmp(&b.index))
    });
    Ok(response.results.into_iter().map(|row| row.index).collect())
}
