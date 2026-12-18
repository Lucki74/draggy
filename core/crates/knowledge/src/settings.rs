//! The user's knowledge stack choices, as the library stores them.

use serde::{Deserialize, Serialize};

use crate::endpoint::check_endpoint;

/// What turns passages into vectors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum EmbedderChoice {
    /// The embedding model bundled with the app.
    #[default]
    Local,
    /// An OpenAI-compatible `/embeddings` endpoint.
    Cloud { url: String, model: String },
}

/// Where the vectors live.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StoreChoice {
    /// The library's own database.
    #[default]
    Embedded,
    Qdrant {
        url: String,
        collection: String,
    },
    Chroma {
        url: String,
        collection: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub embedder: EmbedderChoice,
    pub store: StoreChoice,
}

impl Settings {
    /// Settings read from storage; anything unreadable means the defaults.
    pub fn parse(raw: Option<&str>) -> Self {
        raw.and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default()
    }

    /// Why these settings cannot be used, if they cannot.
    pub fn validate(&self) -> Result<(), String> {
        if let EmbedderChoice::Cloud { url, model } = &self.embedder {
            check_endpoint(url)?;
            if model.trim().is_empty() {
                return Err("Name the embedding model.".to_owned());
            }
        }
        match &self.store {
            StoreChoice::Embedded => {}
            StoreChoice::Qdrant { url, collection } | StoreChoice::Chroma { url, collection } => {
                check_endpoint(url)?;
                if !valid_collection(collection) {
                    return Err(
                        "A collection name uses letters, digits, dashes and underscores."
                            .to_owned(),
                    );
                }
            }
        }
        Ok(())
    }

    /// The label every indexed file records. A file whose label differs from the current one is embedded again, so
    /// switching the embedder or the store rebuilds the index. The bundled model with the embedded store keeps the
    /// plain model name, which is what libraries indexed before knowledge stacks recorded.
    pub fn index_key(&self, local_model: &str) -> String {
        let embedder = match &self.embedder {
            EmbedderChoice::Local => local_model.to_owned(),
            EmbedderChoice::Cloud { url, model } => {
                format!("cloud:{}@{}", model.trim(), url.trim())
            }
        };
        match &self.store {
            StoreChoice::Embedded => embedder,
            StoreChoice::Qdrant { url, collection } => {
                format!("{embedder}|qdrant:{}/{collection}", url.trim())
            }
            StoreChoice::Chroma { url, collection } => {
                format!("{embedder}|chroma:{}/{collection}", url.trim())
            }
        }
    }
}

fn valid_collection(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_keep_the_old_index_key() {
        assert_eq!(
            Settings::default().index_key("nomic-embed-text"),
            "nomic-embed-text"
        );
        assert_eq!(Settings::parse(Some("not json")), Settings::default());
        assert_eq!(Settings::parse(None), Settings::default());
    }

    #[test]
    fn every_switch_changes_the_index_key() {
        let local = Settings::default();
        let cloud = Settings {
            embedder: EmbedderChoice::Cloud {
                url: "https://api.example.com/v1".into(),
                model: "embed-3".into(),
            },
            store: StoreChoice::Embedded,
        };
        let qdrant = Settings {
            store: StoreChoice::Qdrant {
                url: "http://localhost:6333".into(),
                collection: "docs".into(),
            },
            ..local.clone()
        };
        let keys = [
            local.index_key("m"),
            cloud.index_key("m"),
            qdrant.index_key("m"),
        ];
        assert_ne!(keys[0], keys[1]);
        assert_ne!(keys[0], keys[2]);
        assert_ne!(keys[1], keys[2]);
    }

    #[test]
    fn settings_round_trip_through_json() {
        let settings = Settings {
            embedder: EmbedderChoice::Cloud {
                url: "https://api.example.com/v1".into(),
                model: "embed-3".into(),
            },
            store: StoreChoice::Chroma {
                url: "http://127.0.0.1:8000".into(),
                collection: "notes".into(),
            },
        };
        let text = serde_json::to_string(&settings).unwrap();
        assert!(text.contains("\"kind\":\"cloud\""));
        assert_eq!(Settings::parse(Some(&text)), settings);
    }

    #[test]
    fn a_private_store_address_is_refused_and_loopback_passes() {
        let at = |url: &str| Settings {
            store: StoreChoice::Qdrant {
                url: url.into(),
                collection: "docs".into(),
            },
            ..Settings::default()
        };
        assert!(at("http://localhost:6333").validate().is_ok());
        assert!(at("http://127.0.0.1:6333").validate().is_ok());
        assert!(at("http://192.168.1.20:6333").validate().is_err());
        assert!(at("http://10.0.0.5:6333").validate().is_err());
        assert!(at("http://169.254.169.254").validate().is_err());
        let bad_name = Settings {
            store: StoreChoice::Qdrant {
                url: "http://localhost:6333".into(),
                collection: "a/b".into(),
            },
            ..Settings::default()
        };
        assert!(bad_name.validate().is_err());
    }
}
