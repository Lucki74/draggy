//! Knowledge stacks: the embedder and vector store behind the library, how switching them rebuilds the index, and
//! the citations that open a document at the passage a reply used.

use std::path::Path;

use draggy_knowledge::{CloudEmbedder, EmbedderChoice, Point, Settings, VectorStore};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use super::chunk::normalise;
use super::scan;
use super::store::DEFAULT_EMBED_MODEL;
use super::{Embedder, EngineEmbedder, Pending, RunClaim, data_dir, db, failure, index_folder};
use crate::AppState;
use crate::engines::embed_server::prefixes;
use crate::ipc::storage::blocking;
use crate::ipc::web::keys::{KNOWLEDGE_EMBEDDER, KNOWLEDGE_STORE};
use crate::ipc::{IpcError, Registry};

const META: &str = "stack";
/// Lines of the document shown around a cited passage.
const CONTEXT_LINES: usize = 3;
const MAX_SHOWN_LINES: usize = 80;

pub(super) fn register_all(registry: &mut Registry) {
    register!(registry, "library:stack" => get);
    register!(registry, "library:set-stack" => set);
    register!(registry, "library:passage" => passage);
    register!(registry, "library:open" => open);
}

/// The embedder and store in use, ready to embed and to hold vectors.
pub(super) struct Stack {
    pub settings: Settings,
    /// The bundled model's name, used when the embedder is the local one.
    pub local: String,
    cloud: Option<CloudEmbedder>,
    pub external: Option<VectorStore>,
    engine: EngineEmbedder,
}

impl Stack {
    /// The label indexed files record, so a switch makes every file embed again.
    pub fn key(&self) -> String {
        self.settings.index_key(&self.local)
    }
}

impl Embedder for Stack {
    fn available<'a>(&'a self, _model: &'a str) -> Pending<'a, bool> {
        Box::pin(async move {
            match &self.cloud {
                Some(_) => true,
                None => self.engine.available(&self.local).await,
            }
        })
    }

    fn embed<'a>(
        &'a self,
        _model: &'a str,
        inputs: Vec<String>,
    ) -> Pending<'a, Result<Vec<Vec<f32>>, String>> {
        Box::pin(async move {
            match &self.cloud {
                Some(cloud) => Ok(cloud
                    .embed(&inputs)
                    .await?
                    .iter()
                    .map(|vector| normalise(vector))
                    .collect()),
                None => self.engine.embed(&self.local, inputs).await,
            }
        })
    }

    fn prefixes(&self) -> (&'static str, &'static str) {
        match &self.cloud {
            Some(_) => ("", ""),
            None => prefixes(&self.local),
        }
    }
}

async fn stored_settings(dir: &Path) -> Result<Settings, String> {
    let raw = db(dir, |s| s.meta(META)).await?;
    Ok(Settings::parse(raw.as_deref()))
}

fn local_model(model: String) -> String {
    if model.is_empty() {
        DEFAULT_EMBED_MODEL.to_owned()
    } else {
        model
    }
}

/// The stack the stored settings describe, with its keys from the keystore.
pub(super) async fn load(app: &AppHandle, dir: &Path, model: String) -> Result<Stack, String> {
    let settings = stored_settings(dir).await?;
    build(app, settings, local_model(model))
}

fn build(app: &AppHandle, settings: Settings, local: String) -> Result<Stack, String> {
    let key =
        |slot: &crate::ipc::web::keys::Slot| Some(slot.key(app)).filter(|key| !key.is_empty());
    let cloud = match &settings.embedder {
        EmbedderChoice::Local => None,
        EmbedderChoice::Cloud { url, model } => {
            Some(CloudEmbedder::new(url, model, key(&KNOWLEDGE_EMBEDDER))?)
        }
    };
    let external = VectorStore::from_choice(&settings.store, key(&KNOWLEDGE_STORE))?;
    Ok(Stack {
        settings,
        local,
        cloud,
        external,
        engine: EngineEmbedder::new(app),
    })
}

/// Stores a file's new vectors in the external store, after dropping the ones it held before.
pub(super) async fn push_file(
    store: &VectorStore,
    old_file: Option<i64>,
    file_id: i64,
    source_id: i64,
    ids: &[i64],
    vectors: &[Vec<f32>],
) -> Result<(), String> {
    if let Some(old) = old_file {
        store.delete_file(old).await?;
    }
    let points: Vec<Point> = ids
        .iter()
        .zip(vectors)
        .map(|(id, vector)| Point {
            chunk_id: *id,
            file_id,
            source_id,
            vector: vector.clone(),
        })
        .collect();
    store.upsert(&points).await
}

async fn get(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dir = data_dir(&app);
    Ok(match stored_settings(&dir).await {
        Ok(settings) => json!({
            "success": true,
            "settings": settings,
            "keys": {
                "embedder": KNOWLEDGE_EMBEDDER.status(&app),
                "store": KNOWLEDGE_STORE.status(&app),
            },
        }),
        Err(error) => failure(error),
    })
}

/// Saves the settings and any key given, then rebuilds the index when the embedder or the store changed.
async fn set(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let settings: Settings = match args.first().cloned().map(serde_json::from_value) {
        Some(Ok(settings)) => settings,
        _ => return Ok(failure("Those settings could not be read.")),
    };
    if let Err(error) = settings.validate() {
        return Ok(failure(error));
    }
    let keys = args.get(1);
    for (field, slot) in [
        ("embedder", &KNOWLEDGE_EMBEDDER),
        ("store", &KNOWLEDGE_STORE),
    ] {
        if let Some(value) = keys
            .and_then(|keys| keys.get(field))
            .and_then(Value::as_str)
        {
            let answer = slot.set(&app, value);
            if let Some(error) = answer["error"].as_str() {
                return Ok(failure(error));
            }
        }
    }
    let local = local_model(super::given(args.get(2)));
    let dir = data_dir(&app);
    let Some(_claim) = RunClaim::take() else {
        return Ok(failure("An index run is already in progress."));
    };
    let old = match stored_settings(&dir).await {
        Ok(old) => old,
        Err(error) => return Ok(failure(error)),
    };
    let text = serde_json::to_string(&settings).unwrap_or_default();
    if let Err(error) = db(&dir, move |s| s.set_meta(META, &text)).await {
        return Ok(failure(error));
    }
    if old.index_key(&local) == settings.index_key(&local) {
        return Ok(json!({ "success": true, "rebuilt": false }));
    }
    // The same external collection with another embedder holds vectors of the old size, so it starts over.
    let reset = old.store == settings.store && old.embedder != settings.embedder;
    let stack = match build(&app, settings, local) {
        Ok(stack) => stack,
        Err(error) => return Ok(failure(error)),
    };
    Ok(match rebuild(&app, &dir, &stack, reset).await {
        Ok(outcome) => {
            json!({ "success": outcome["success"] == json!(true), "rebuilt": true, "outcome": outcome })
        }
        Err(error) => failure(error),
    })
}

/// Indexes every source again with the stack's embedder and store.
pub(super) async fn rebuild(
    app: &AppHandle,
    dir: &Path,
    stack: &Stack,
    reset: bool,
) -> Result<Value, String> {
    if !stack.available("").await {
        return Ok(json!({ "success": false, "error": super::NOT_AVAILABLE }));
    }
    if let (true, Some(store)) = (reset, &stack.external) {
        store.reset().await?;
    }
    let sources = db(dir, |s| s.list_sources(None)).await?;
    let mut last = json!({ "success": true });
    for source in sources {
        let (Some(path), Some(id)) = (source["path"].as_str(), source["id"].as_i64()) else {
            continue;
        };
        last = index_folder(app, dir, stack, path.into(), id).await?;
        if last["success"] != json!(true)
            && last
                .get("error")
                .is_some_and(|e| e != super::FOLDER_GONE && e != super::FOLDER_NOT_READ)
        {
            return Ok(last);
        }
    }
    app.state::<AppState>().diag.info(
        "library",
        "index rebuilt",
        Some(json!({ "key": stack.key() })),
    );
    Ok(last)
}

/// The 1-based lines a passage spans in its document, found by its first words; `None` when it cannot be found.
pub(super) fn locate(document: &str, passage: &str) -> Option<(usize, usize)> {
    let first = passage
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let span = passage.lines().count().max(1);
    for length in [48, 24] {
        let probe: String = first.chars().take(length).collect();
        if probe.chars().count() < 8 && length != 24 {
            continue;
        }
        if let Some(index) = document
            .lines()
            .position(|line| line.contains(probe.as_str()))
        {
            return Some((index + 1, index + span));
        }
    }
    None
}

/// The document around a cited passage: its path, the lines it spans, and those lines with a little context.
async fn passage(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(id) = args.first().and_then(Value::as_i64) else {
        return Ok(failure("No passage was named."));
    };
    let dir = data_dir(&app);
    let found = match db(&dir, move |s| s.passage(id)).await {
        Ok(Some(found)) => found,
        Ok(None) => return Ok(failure("That passage is no longer in the library.")),
        Err(error) => return Ok(failure(error)),
    };
    let (path, heading, text) = found;
    let file = path.clone();
    let document = blocking(move || scan::read_text(Path::new(&file)))
        .await
        .ok()
        .and_then(Result::ok);
    let mut out = view(&path, &heading, &text, document.as_deref());
    out["success"] = json!(true);
    Ok(out)
}

/// What the citation view shows. Without the document, the passage alone.
fn view(path: &str, heading: &str, text: &str, document: Option<&str>) -> Value {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_owned());
    let located = document.and_then(|document| locate(document, text).map(|span| (document, span)));
    let Some((document, (start, end))) = located else {
        let lines: Vec<Value> = text
            .lines()
            .map(|line| json!({ "n": 0, "text": line }))
            .collect();
        return json!({ "path": path, "name": name, "heading": heading, "line": 0, "end": 0, "lines": lines });
    };
    let from = start.saturating_sub(CONTEXT_LINES).max(1);
    let to = (end + CONTEXT_LINES).min(from + MAX_SHOWN_LINES - 1);
    let lines: Vec<Value> = document
        .lines()
        .enumerate()
        .skip(from - 1)
        .take(to + 1 - from)
        .map(|(index, line)| json!({ "n": index + 1, "text": line }))
        .collect();
    json!({ "path": path, "name": name, "heading": heading, "line": start, "end": end, "lines": lines })
}

/// Opens the document a passage came from. The path comes from the library, never from the page.
async fn open(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(id) = args.first().and_then(Value::as_i64) else {
        return Ok(failure("No passage was named."));
    };
    let dir = data_dir(&app);
    let path = match db(&dir, move |s| s.passage(id)).await {
        Ok(Some((path, _, _))) => path,
        Ok(None) => return Ok(failure("That passage is no longer in the library.")),
        Err(error) => return Ok(failure(error)),
    };
    Ok(match app.opener().open_path(&path, None::<&str>) {
        Ok(()) => json!({ "success": true }),
        Err(error) => failure(error),
    })
}

/// The line each hit starts on, read from its file once per file.
pub(super) async fn add_lines(hits: &mut [super::store::Hit]) {
    let mut documents: std::collections::HashMap<String, Option<String>> = Default::default();
    for hit in hits.iter_mut() {
        if !documents.contains_key(&hit.path) {
            let file = hit.path.clone();
            let text = blocking(move || scan::read_text(Path::new(&file)))
                .await
                .ok()
                .and_then(Result::ok);
            documents.insert(hit.path.clone(), text);
        }
        if let Some(Some(document)) = documents.get(&hit.path) {
            hit.line = locate(document, &hit.text).map_or(0, |span| span.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# Contract\n\nIntro line.\n\n## Payment terms\n\nPayment is due within thirty days of the invoice date.\nLate fees apply after that.\n\n## Notice\n\nEither party may end this with notice.";

    #[test]
    fn a_passage_is_found_at_its_line() {
        let passage =
            "Payment is due within thirty days of the invoice date.\nLate fees apply after that.";
        assert_eq!(locate(DOC, passage), Some((7, 8)));
        assert_eq!(
            locate(DOC, "Either party may end this with notice."),
            Some((12, 12))
        );
        assert_eq!(
            locate(DOC, "Nothing like this is in the document at all."),
            None
        );
    }

    #[test]
    fn the_view_shows_the_passage_with_context() {
        let view = view(
            "C:/docs/contract.md",
            "Payment terms",
            "Payment is due within thirty days of the invoice date.",
            Some(DOC),
        );
        assert_eq!(view["line"], 7);
        assert_eq!(view["name"], "contract.md");
        let lines = view["lines"].as_array().unwrap();
        assert_eq!(lines.first().unwrap()["n"], 4);
        assert!(lines.iter().any(|line| line["n"] == 7 && line["text"].as_str().unwrap().starts_with("Payment")));
    }

    #[test]
    fn without_the_document_the_view_is_the_passage() {
        let view = view("C:/gone.md", "", "Only this.", None);
        assert_eq!(view["line"], 0);
        assert_eq!(view["lines"][0]["text"], "Only this.");
    }
}
