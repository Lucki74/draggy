//! A cloud embedder behind an OpenAI-compatible `/embeddings` endpoint.

use serde_json::{Value, json};
use url::Url;

use crate::endpoint::check_endpoint;
use crate::{client, json_of};

const BATCH: usize = 64;

pub struct CloudEmbedder {
    base: Url,
    model: String,
    key: Option<String>,
}

impl CloudEmbedder {
    /// An embedder at `url` (the API base, such as `https://api.openai.com/v1`), refused if the address is private.
    pub fn new(url: &str, model: &str, key: Option<String>) -> Result<Self, String> {
        let base = check_endpoint(url)?;
        let model = model.trim();
        if model.is_empty() {
            return Err("Name the embedding model.".to_owned());
        }
        Ok(Self {
            base,
            model: model.to_owned(),
            key: key.filter(|key| !key.trim().is_empty()),
        })
    }

    fn endpoint(&self) -> String {
        format!("{}/embeddings", self.base.as_str().trim_end_matches('/'))
    }

    /// One vector per text, in order.
    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, String> {
        let endpoint = self.endpoint();
        let http = client(&endpoint)?;
        let mut vectors = Vec::with_capacity(texts.len());
        for batch in texts.chunks(BATCH) {
            let mut request = http
                .post(&endpoint)
                .json(&json!({ "model": self.model, "input": batch }));
            if let Some(key) = &self.key {
                request = request.bearer_auth(key);
            }
            let response = request
                .send()
                .await
                .map_err(|error| format!("The embedder did not answer: {error}"))?;
            let body = json_of(response).await?;
            vectors.extend(parse_embeddings(&body, batch.len())?);
        }
        Ok(vectors)
    }
}

/// The `data[].embedding` arrays, put back in input order by their `index`.
fn parse_embeddings(body: &Value, expected: usize) -> Result<Vec<Vec<f32>>, String> {
    let data = body["data"]
        .as_array()
        .ok_or("The embedder's answer has no data.")?;
    let mut out: Vec<Option<Vec<f32>>> = vec![None; expected];
    for (position, item) in data.iter().enumerate() {
        let index = item["index"]
            .as_u64()
            .map_or(position, |index| index as usize);
        let vector: Vec<f32> = item["embedding"]
            .as_array()
            .ok_or("The embedder sent an entry with no embedding.")?
            .iter()
            .map(|number| number.as_f64().unwrap_or(0.0) as f32)
            .collect();
        if let Some(slot) = out.get_mut(index) {
            *slot = Some(vector);
        }
    }
    out.into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| format!("The embedder sent fewer than the {expected} vectors asked for."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embeddings_come_back_in_input_order() {
        let body = json!({ "data": [
            { "index": 1, "embedding": [0.0, 1.0] },
            { "index": 0, "embedding": [1.0, 0.0] }
        ]});
        assert_eq!(
            parse_embeddings(&body, 2).unwrap(),
            vec![vec![1.0, 0.0], vec![0.0, 1.0]]
        );
        assert!(parse_embeddings(&body, 3).is_err());
    }

    #[test]
    fn a_private_embedder_is_refused() {
        assert!(CloudEmbedder::new("http://192.168.0.2:11434/v1", "m", None).is_err());
        assert!(CloudEmbedder::new("http://localhost:11434/v1", "m", None).is_ok());
        assert!(CloudEmbedder::new("https://api.example.com/v1", " ", None).is_err());
    }
}
