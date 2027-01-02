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

use std::sync::OnceLock;
use std::time::Duration;

use draggy_web::proxy::Clients;

/// Shorter than the 5 seconds after which many servers close an idle connection, so requests rarely race that close.
const POOL_IDLE: Duration = Duration::from_secs(4);

/// The shared client for `url`, so requests reuse connections. A failed build is not kept: the next request tries again.
/// It never follows a redirect, so an allowed address cannot hand a request on to one that is not.
pub(crate) fn client(url: &str) -> Result<&'static reqwest::Client, String> {
    static CLIENTS: OnceLock<Clients> = OnceLock::new();
    if let Some(clients) = CLIENTS.get() {
        return Ok(clients.for_url(url));
    }
    let built = Clients::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .pool_idle_timeout(POOL_IDLE)
    })
    .map_err(|error| error.to_string())?;
    Ok(CLIENTS.get_or_init(|| built).for_url(url))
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
