//! A Qdrant or Chroma server holding the library's vectors. Each point is a passage: its id is the library's chunk id
//! and its payload names the file and the source, so a file can be dropped and a search kept to one project.

use serde_json::{Value, json};
use url::Url;

use crate::endpoint::check_endpoint;
use crate::settings::StoreChoice;
use crate::{client, json_of};

const BATCH: usize = 256;
const CHROMA_ROOT: &str = "api/v2/tenants/default_tenant/databases/default_database/collections";

/// One passage's vector.
#[derive(Clone, Debug, PartialEq)]
pub struct Point {
    pub chunk_id: i64,
    pub file_id: i64,
    pub source_id: i64,
    pub vector: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Qdrant,
    Chroma,
}

pub struct VectorStore {
    kind: Kind,
    base: Url,
    collection: String,
    key: Option<String>,
}

impl VectorStore {
    /// The external store the settings name, or `None` for the embedded one.
    pub fn from_choice(choice: &StoreChoice, key: Option<String>) -> Result<Option<Self>, String> {
        let (kind, url, collection) = match choice {
            StoreChoice::Embedded => return Ok(None),
            StoreChoice::Qdrant { url, collection } => (Kind::Qdrant, url, collection),
            StoreChoice::Chroma { url, collection } => (Kind::Chroma, url, collection),
        };
        let base = check_endpoint(url)?;
        Ok(Some(Self {
            kind,
            base,
            collection: collection.trim().to_owned(),
            key: key.filter(|key| !key.trim().is_empty()),
        }))
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base.as_str().trim_end_matches('/'))
    }

    async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        let url = self.url(path);
        let mut request = client(&url)?.request(method, &url);
        if let Some(key) = &self.key {
            request = match self.kind {
                Kind::Qdrant => request.header("api-key", key),
                Kind::Chroma => request.bearer_auth(key),
            };
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("The vector store did not answer: {error}"))?;
        json_of(response)
            .await
            .map_err(|error| error.replacen("The server", "The vector store", 1))
    }

    /// Chroma's id for the collection, made if it is missing.
    async fn chroma_id(&self) -> Result<String, String> {
        let body = json!({ "name": self.collection, "get_or_create": true, "metadata": { "hnsw:space": "cosine" } });
        let made = self
            .call(reqwest::Method::POST, CHROMA_ROOT, Some(body))
            .await?;
        made["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "Chroma did not say which collection it made.".to_owned())
    }

    /// Makes the collection for vectors of `size` numbers if it does not exist yet.
    pub async fn ensure(&self, size: usize) -> Result<(), String> {
        match self.kind {
            Kind::Qdrant => {
                let path = format!("collections/{}", self.collection);
                if self.call(reqwest::Method::GET, &path, None).await.is_ok() {
                    return Ok(());
                }
                let body = json!({ "vectors": { "size": size, "distance": "Cosine" } });
                self.call(reqwest::Method::PUT, &path, Some(body))
                    .await
                    .map(drop)
            }
            Kind::Chroma => self.chroma_id().await.map(drop),
        }
    }

    /// Drops the whole collection, before a rebuild with a different embedder whose vectors have another size.
    pub async fn reset(&self) -> Result<(), String> {
        let path = match self.kind {
            Kind::Qdrant => format!("collections/{}", self.collection),
            Kind::Chroma => format!("{CHROMA_ROOT}/{}", self.collection),
        };
        match self.call(reqwest::Method::DELETE, &path, None).await {
            // A collection that is not there is already reset.
            Err(error) if error.contains("404") => Ok(()),
            other => other.map(drop),
        }
    }

    pub async fn upsert(&self, points: &[Point]) -> Result<(), String> {
        let Some(first) = points.first() else {
            return Ok(());
        };
        self.ensure(first.vector.len()).await?;
        let chroma = match self.kind {
            Kind::Chroma => Some(self.chroma_id().await?),
            Kind::Qdrant => None,
        };
        for batch in points.chunks(BATCH) {
            match &chroma {
                None => {
                    let points: Vec<Value> = batch
                        .iter()
                        .map(|point| {
                            json!({
                                "id": point.chunk_id,
                                "vector": point.vector,
                                "payload": { "file_id": point.file_id, "source_id": point.source_id }
                            })
                        })
                        .collect();
                    let path = format!("collections/{}/points?wait=true", self.collection);
                    self.call(
                        reqwest::Method::PUT,
                        &path,
                        Some(json!({ "points": points })),
                    )
                    .await?;
                }
                Some(id) => {
                    let body = json!({
                        "ids": batch.iter().map(|point| point.chunk_id.to_string()).collect::<Vec<_>>(),
                        "embeddings": batch.iter().map(|point| &point.vector).collect::<Vec<_>>(),
                        "metadatas": batch
                            .iter()
                            .map(|point| json!({ "file_id": point.file_id, "source_id": point.source_id }))
                            .collect::<Vec<_>>(),
                    });
                    self.call(
                        reqwest::Method::POST,
                        &format!("{CHROMA_ROOT}/{id}/upsert"),
                        Some(body),
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// Removes every passage of one file.
    pub async fn delete_file(&self, file_id: i64) -> Result<(), String> {
        match self.kind {
            Kind::Qdrant => {
                let body = json!({ "filter": { "must": [{ "key": "file_id", "match": { "value": file_id } }] } });
                let path = format!("collections/{}/points/delete?wait=true", self.collection);
                match self.call(reqwest::Method::POST, &path, Some(body)).await {
                    Err(error) if error.contains("404") => Ok(()),
                    other => other.map(drop),
                }
            }
            Kind::Chroma => {
                let id = self.chroma_id().await?;
                let body = json!({ "where": { "file_id": file_id } });
                self.call(
                    reqwest::Method::POST,
                    &format!("{CHROMA_ROOT}/{id}/delete"),
                    Some(body),
                )
                .await
                .map(drop)
            }
        }
    }

    /// The `limit` nearest passages to `vector` among `sources`, best first, as (chunk id, similarity).
    pub async fn search(
        &self,
        vector: &[f32],
        limit: usize,
        sources: &[i64],
    ) -> Result<Vec<(i64, f32)>, String> {
        if sources.is_empty() || vector.is_empty() {
            return Ok(Vec::new());
        }
        match self.kind {
            Kind::Qdrant => {
                let body = json!({
                    "vector": vector,
                    "limit": limit,
                    "filter": { "must": [{ "key": "source_id", "match": { "any": sources } }] }
                });
                let path = format!("collections/{}/points/search", self.collection);
                let found = match self.call(reqwest::Method::POST, &path, Some(body)).await {
                    Err(error) if error.contains("404") => return Ok(Vec::new()),
                    other => other?,
                };
                Ok(found["result"]
                    .as_array()
                    .map(|hits| {
                        hits.iter()
                            .filter_map(|hit| {
                                Some((hit["id"].as_i64()?, hit["score"].as_f64()? as f32))
                            })
                            .collect()
                    })
                    .unwrap_or_default())
            }
            Kind::Chroma => {
                let id = self.chroma_id().await?;
                let body = json!({
                    "query_embeddings": [vector],
                    "n_results": limit,
                    "where": { "source_id": { "$in": sources } },
                    "include": ["distances"]
                });
                let found = self
                    .call(
                        reqwest::Method::POST,
                        &format!("{CHROMA_ROOT}/{id}/query"),
                        Some(body),
                    )
                    .await?;
                let ids = found["ids"][0].as_array().cloned().unwrap_or_default();
                let distances = found["distances"][0]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                Ok(ids
                    .iter()
                    .zip(distances.iter())
                    .filter_map(|(id, distance)| {
                        let chunk = id.as_str()?.parse().ok()?;
                        // Chroma reports cosine distance; similarity is one minus it.
                        Some((chunk, 1.0 - distance.as_f64()? as f32))
                    })
                    .collect())
            }
        }
    }
}
