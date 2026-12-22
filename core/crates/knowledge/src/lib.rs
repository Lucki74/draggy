//! Knowledge stacks: the choices behind a project's document library. Which embedder turns passages into vectors (the
//! bundled local model or a cloud one the user picks) and where the vectors live (the embedded store, or a Qdrant or
//! Chroma server at a URL the user typed). The library keeps passages and keyword search in its own database either
//! way; an external store only holds the vectors, keyed by the library's passage id.

pub mod embedder;
pub mod endpoint;
pub mod settings;
pub mod store;

pub use embedder::CloudEmbedder;
pub use endpoint::check_endpoint;
pub use settings::{EmbedderChoice, Settings, StoreChoice};
pub use store::{Point, VectorStore};

use std::time::Duration;

/// A client that never follows a redirect, so an allowed address cannot hand a request on to one that is not.
pub(crate) fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())
}

/// The response's JSON, or its status and body as the error.
pub(crate) async fn json_of(response: reqwest::Response) -> Result<serde_json::Value, String> {
    let status = response.status();
    let body = response.text().await.map_err(|error| error.to_string())?;
    if !status.is_success() {
        let detail: String = body.chars().take(300).collect();
        return Err(format!("The server answered {status}: {detail}"));
    }
    if body.trim().is_empty() {
        return Ok(serde_json::Value::Null);
    }
    serde_json::from_str(&body)
        .map_err(|error| format!("The server sent something that is not JSON: {error}"))
}
