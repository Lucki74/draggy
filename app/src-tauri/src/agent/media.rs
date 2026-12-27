//! The tools that make or look at media and documents in the app: pictures (`app/src/tools/image.ts`), the
//! document library (`search_library` of `app/src/tools/builtin.ts`), created files and videos. Each goes through the
//! handler the window uses, so a turn here saves, cancels and reports the same way.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use draggy_agent::agent_loop::{CancelToken, ToolContext};
use draggy_agent::image_reference::{dropped_notice, reference_strength};
use draggy_agent::resume::{LibraryHit, SearchStep};
use draggy_agent::task_manager::Message;
use draggy_agent::video_handle::{VIDEO_REF_PREFIX, video_ref_of};
use draggy_agent_tools::documents::{DocumentsGroup, PdfWriter};
use draggy_agent_tools::video::{
    ChatVideo, Frame, Frames, ImportedVideo, MediaVideoBackend, VIDEO_INDEX_WAIT, VideoBackend,
};
use draggy_agent_tools::{TextLookup, ToolGroup, ToolSpec, parse_specs};
use draggy_media::VideoIndex;
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Listener, Manager};

use super::RunContext;
use crate::AppState;

/// How often a running image job looks for a stop, and an index build for its end.
const POLL: Duration = Duration::from_millis(50);
const INDEX_POLL: Duration = Duration::from_millis(250);
const LIBRARY_PASSAGES: u32 = 6;
const DOCS: &str = "https://docs.draggy.org";

/// Where the media tools save what they make, as the window decides it for a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// The project of a Code chat, by workspace id.
    Project(String),
    /// A chat's own folder, where its commands run, by chat id.
    ChatFolder(String),
    /// The shared created-files folder.
    Created,
}

impl Output {
    pub fn of(has_folder: bool, chat_folder: bool, workspace_id: &str, chat_id: &str) -> Self {
        if has_folder {
            let workspace = if workspace_id.is_empty() {
                "default"
            } else {
                workspace_id
            };
            Self::Project(workspace.to_owned())
        } else if chat_folder && !chat_id.is_empty() {
            Self::ChatFolder(chat_id.to_owned())
        } else {
            Self::Created
        }
    }

    /// The workspace a picture is saved into; None for the created files.
    fn workspace(&self) -> Option<String> {
        match self {
            Self::Project(workspace) => Some(workspace.clone()),
            Self::ChatFolder(chat) => Some(format!("chat:{chat}")),
            Self::Created => None,
        }
    }
}

/// A picture of the chat, `img_1`, `img_2`… in order of appearance, as `trackImages` numbers them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatImage {
    pub id: String,
    /// What the picture was asked for, or the attachment's file name.
    pub label: String,
    pub source: ImageSource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSource {
    /// An attachment, as a data URL.
    Attached(String),
    Project {
        workspace: String,
        path: String,
    },
    /// A file in the created-files folder.
    Created(String),
}

impl ImageSource {
    /// The starting picture of a request that changes this one.
    fn init(&self) -> Value {
        match self {
            Self::Attached(data_url) => json!({ "kind": "attachment", "dataUrl": data_url }),
            Self::Project { workspace, path } => {
                json!({ "kind": "project", "workspaceId": workspace, "path": path, "optional": true })
            }
            Self::Created(path) => json!({ "kind": "created", "path": path }),
        }
    }
}

/// The pictures in these messages: attachments, then each message's finished image steps.
pub fn chat_images(messages: &[Message]) -> Vec<ChatImage> {
    let mut images: Vec<ChatImage> = Vec::new();
    for message in messages {
        for file in message.attachments.iter().flatten() {
            if !file.kind.starts_with("image/") || file.content.is_empty() {
                continue;
            }
            let data_url = if file.content.starts_with("data:") {
                file.content.clone()
            } else {
                format!("data:{};base64,{}", file.kind, file.content)
            };
            images.push(ChatImage {
                id: format!("img_{}", images.len() + 1),
                label: file.name.clone(),
                source: ImageSource::Attached(data_url),
            });
        }
        for step in message.steps.iter().flatten() {
            let Some(info) = step.image.as_ref().filter(|_| step.kind == "image") else {
                continue;
            };
            let Some(path) = info.path.clone().filter(|_| info.status == "done") else {
                continue;
            };
            let source = if info.extra.get("location") == Some(&json!("project")) {
                let workspace = info.extra.get("workspaceId").and_then(Value::as_str);
                ImageSource::Project {
                    workspace: workspace
                        .filter(|id| !id.is_empty())
                        .unwrap_or("default")
                        .to_owned(),
                    path,
                }
            } else {
                ImageSource::Created(path)
            };
            images.push(ChatImage {
                id: format!("img_{}", images.len() + 1),
                label: info.prompt.clone(),
                source,
            });
        }
    }
    images
}

/// `String(value)` for the values a model sends.
fn js_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// An argument that JavaScript reads as true: present, and not null, false, 0 or "".
fn truthy(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        _ => true,
    })
}

/// `numberArg`: a finite `Number(value)`, with a missing, null or empty value left out.
fn number_arg(value: Option<&Value>) -> Option<f64> {
    let parsed = match value? {
        Value::Number(number) => number.as_f64(),
        Value::String(text) if text.is_empty() => None,
        Value::String(text) if text.trim().is_empty() => Some(0.0),
        Value::String(text) => text.trim().parse().ok(),
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        _ => None,
    };
    parsed.filter(|number| number.is_finite())
}

/// A number as JSON writes it in JavaScript: whole numbers without a decimal point.
fn js_number(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9e15 {
        json!(number as i64)
    } else {
        json!(number)
    }
}

/// Inserts `value`, or takes the key out as an `undefined` field would be.
fn set(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match value {
        Some(value) => map.insert(key.to_owned(), value),
        None => map.remove(key),
    };
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// A fresh id for an image request, as `generateId` makes one.
fn request_id() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// One `generate_image` call before it runs: the request for `sd:generate` and the step's first picture info.
#[derive(Debug, PartialEq)]
struct ImageJob {
    request: Value,
    info: Map<String, Value>,
    /// The chat picture it starts from.
    reference: Option<String>,
    /// The project path it saves to.
    target: Option<String>,
}

/// Reads the arguments as `generateImage.run` does. Err is the tool result for a reference that is not there.
fn plan_image(
    args: &Value,
    output: &Output,
    images: &[ChatImage],
    chat_id: &str,
    request_id: &str,
    started_at: u64,
) -> Result<ImageJob, String> {
    let prompt = js_text(&args["prompt"]).trim().to_owned();
    let workspace = output.workspace();
    let target = workspace.as_ref().map(|_| {
        let path = truthy(args.get("path")).map(js_text).unwrap_or_default();
        let path = path.trim();
        if path.is_empty() {
            let slug = crate::engines::image_models::requests::slug_for(&prompt);
            format!("assets/generated/{slug}.png")
        } else {
            path.to_owned()
        }
    });
    let wanted = args
        .get("reference_image")
        .filter(|value| !value.is_null() && **value != json!(""))
        .map(js_text);
    let reference = wanted.as_ref().and_then(|wanted| {
        let id = wanted.trim().to_lowercase();
        images.iter().find(|image| image.id == id)
    });
    if let (Some(wanted), None) = (&wanted, reference) {
        let known: Vec<&str> = images.iter().map(|image| image.id.as_str()).collect();
        let pictures = if known.is_empty() {
            " No picture has been made or attached yet.".to_owned()
        } else {
            format!(" Pictures: {}.", known.join(", "))
        };
        return Err(format!(
            "TOOL RESULT (generate_image): There is no picture {wanted} in this chat.{pictures}"
        ));
    }

    let size = |key: &str| number_arg(args.get(key)).map(js_number);
    let title = truthy(args.get("title"))
        .map(|title| js_text(title).trim().chars().take(80).collect::<String>())
        .filter(|title| !title.is_empty());
    let mut info = Map::new();
    info.insert("prompt".to_owned(), json!(prompt));
    info.insert("status".to_owned(), json!("loading-model"));
    info.insert("requestId".to_owned(), json!(request_id));
    set(&mut info, "workspaceId", workspace.clone().map(Value::from));
    set(&mut info, "width", size("width"));
    set(&mut info, "height", size("height"));
    info.insert("startedAt".to_owned(), json!(started_at));
    set(
        &mut info,
        "reference",
        reference.map(|image| json!(image.id)),
    );
    set(&mut info, "title", title.map(Value::from));
    info.insert(
        "imageId".to_owned(),
        json!(format!("img_{}", images.len() + 1)),
    );

    let strength = reference_strength(reference.is_some(), number_arg(args.get("strength")));
    let init = match (reference, &workspace, truthy(args.get("source"))) {
        (Some(image), _, _) => Some(image.source.init()),
        (None, Some(workspace), Some(source)) => {
            Some(json!({ "kind": "project", "workspaceId": workspace, "path": js_text(source) }))
        }
        _ => None,
    };
    let destination = match (&workspace, &target) {
        (Some(workspace), Some(path)) => json!({
            "kind": "project",
            "workspaceId": workspace,
            "path": path,
            "chatId": chat_id,
            "overwrite": matches!(args.get("overwrite"), Some(value) if *value == json!(true) || *value == json!("true")),
        }),
        _ => json!({ "kind": "chat" }),
    };
    let mut request = Map::new();
    request.insert("requestId".to_owned(), json!(request_id));
    request.insert("prompt".to_owned(), json!(prompt));
    set(
        &mut request,
        "negativePrompt",
        truthy(args.get("negative_prompt")).map(|text| json!(js_text(text))),
    );
    set(&mut request, "width", size("width"));
    set(&mut request, "height", size("height"));
    set(&mut request, "steps", size("steps"));
    set(&mut request, "seed", size("seed"));
    set(&mut request, "strength", strength.map(js_number));
    request.insert("fitModel".to_owned(), json!(true));
    set(&mut request, "init", init);
    request.insert("destination".to_owned(), destination);
    Ok(ImageJob {
        request: Value::Object(request),
        info,
        reference: reference.map(|image| image.id.clone()),
        target,
    })
}

/// `applyImageProgress`: the step as a progress event leaves it.
fn apply_progress(info: &mut Map<String, Value>, progress: &Value) {
    let status = progress["status"].as_str().unwrap_or("");
    match status {
        "queued" => {
            info.insert("status".to_owned(), json!("queued"));
            let position = progress.get("position").filter(|value| !value.is_null());
            info.insert(
                "queuePosition".to_owned(),
                position.cloned().unwrap_or(json!(0)),
            );
        }
        "loading-model" | "generating" => {
            info.insert("status".to_owned(), json!(status));
            info.remove("queuePosition");
        }
        _ => {}
    }
}

/// `finishImageStep`: the step once the job has ended.
fn finish_info(
    info: &mut Map<String, Value>,
    result: &Value,
    location: &str,
    text: &dyn TextLookup,
) {
    info.remove("queuePosition");
    info.insert("finishedAt".to_owned(), json!(now_ms()));
    if result["success"] == json!(true) {
        info.insert("status".to_owned(), json!("done"));
        info.insert("location".to_owned(), json!(location));
        for key in ["path", "filename", "width", "height", "seed", "model"] {
            set(
                info,
                key,
                result.get(key).filter(|value| !value.is_null()).cloned(),
            );
        }
        set(
            info,
            "referenceDropped",
            truthy(result.get("referenceDropped")).cloned(),
        );
        info.remove("error");
    } else if result["code"] == json!("E_CANCELLED") {
        info.insert("status".to_owned(), json!("cancelled"));
    } else {
        info.insert("status".to_owned(), json!("error"));
        info.insert("error".to_owned(), json!(image_failure(result, text)));
    }
}

/// Image engine failures by code: the message key, and the docs article on it where there is one.
const IMAGE_ERRORS: &[(&str, &str, Option<&str>)] = &[
    ("E_VRAM", "imageErrorMemory", Some("image-out-of-memory")),
    ("E_ENGINE_MISSING", "imageErrorNoEngine", None),
    (
        "E_ENGINE_START",
        "imageErrorEngineStart",
        Some("image-engine-would-not-start"),
    ),
    (
        "E_LOAD_TIMEOUT",
        "imageErrorLoadTimeout",
        Some("image-engine-would-not-start"),
    ),
    (
        "E_CRASH",
        "imageErrorCrash",
        Some("image-engine-would-not-start"),
    ),
    (
        "missing-library",
        "imageErrorMissingLibrary",
        Some("image-engine-would-not-start"),
    ),
    (
        "unsupported-cpu",
        "imageErrorUnsupportedCpu",
        Some("image-engine-unsupported-cpu"),
    ),
    (
        "unsupported-platform",
        "imageErrorUnsupportedPlatform",
        None,
    ),
    ("download-failed", "imageErrorEngineDownload", None),
    ("E_MODEL_MISSING", "imageErrorNoModel", None),
    ("E_MODEL_GONE", "imageErrorModelGone", None),
    (
        "E_MODEL_HASH",
        "imageErrorModelDamaged",
        Some("image-model-damaged"),
    ),
    ("E_BUSY", "imageErrorBusy", None),
    ("E_EXISTS", "imageErrorExists", None),
    ("E_PATH", "imageErrorPath", None),
    ("E_LORA", "imageErrorLora", None),
    ("E_INIT_IMAGE", "imageErrorStartImage", None),
];

/// `say`: the text for `key` with each `{name}` filled from `params`, or emptied.
fn say(text: &dyn TextLookup, key: &str, params: &Map<String, Value>) -> String {
    let template = text.text(key);
    let mut out = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .find(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
            .unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            if let Some(value) = params.get(&after[..name_len]) {
                out.push_str(&js_text(value));
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// `imageFailure` with Markdown links. The article link is the English page's: the tools do not know the language.
fn image_failure(result: &Value, text: &dyn TextLookup) -> String {
    let error = result
        .get("error")
        .filter(|value| !value.is_null())
        .map(js_text);
    let known = ["code", "kind"].iter().find_map(|field| {
        let code = result[*field].as_str()?;
        IMAGE_ERRORS.iter().find(|(name, _, _)| *name == code)
    });
    let Some((_, key, slug)) = known else {
        let reason =
            Map::from_iter([("reason".to_owned(), json!(error.unwrap_or_default().trim()))]);
        return say(text, "imageErrorFailed", &reason);
    };
    let mut params = result["params"].as_object().cloned().unwrap_or_default();
    let reason = truthy(params.get("reason"))
        .map(js_text)
        .or(error)
        .unwrap_or_default();
    params.insert("reason".to_owned(), json!(reason));
    let message = say(text, key, &params);
    match slug {
        Some(slug) => format!(
            "{message} [{}]({DOCS}/error#{slug})",
            say(text, "engineErrorLink", &Map::new())
        ),
        None => message,
    }
}

/// What `generate_image` tells the model once the job has ended.
fn image_result(
    result: &Value,
    image_id: &str,
    title: Option<&str>,
    reference: Option<&str>,
    target: Option<&str>,
) -> String {
    if result["success"] == json!(true) {
        let shown = |key: &str| {
            result
                .get(key)
                .filter(|value| !value.is_null())
                .map_or_else(|| "undefined".to_owned(), js_text)
        };
        let size =
            if truthy(result.get("width")).is_some() && truthy(result.get("height")).is_some() {
                format!(
                    " ({}x{}, seed {})",
                    shown("width"),
                    shown("height"),
                    shown("seed")
                )
            } else {
                String::new()
            };
        let dropped = if truthy(result.get("referenceDropped")).is_some() {
            dropped_notice(reference.unwrap_or("picture"))
        } else {
            String::new()
        };
        return format!(
            "TOOL RESULT (generate_image): Saved {} as {image_id}{size}. The user can already see the picture; do not describe it as if they cannot. To show it in your answer, put {{image}}{image_id}|{}{{image}} on a line of its own.{dropped}",
            shown("path"),
            title.unwrap_or("A short title"),
        );
    }
    match result["code"].as_str() {
        Some("E_CANCELLED") => {
            "TOOL RESULT (generate_image): The user stopped the image before it was finished."
                .to_owned()
        }
        Some("E_EXISTS") => {
            let path = result["params"]["path"]
                .as_str()
                .filter(|path| !path.is_empty())
                .or(target)
                .unwrap_or("undefined");
            format!(
                "TOOL RESULT (generate_image): {path} already exists. Choose another path, or set overwrite to true only if the user asked to replace it."
            )
        }
        _ => {
            let said = truthy(result.get("error"))
                .or(result.get("code"))
                .map_or_else(|| "undefined".to_owned(), js_text);
            format!("TOOL RESULT (generate_image): Failed - {said}")
        }
    }
}

/// The step of a picture being drawn.
fn image_step(id: &str, info: &Map<String, Value>) -> SearchStep {
    let status = info["status"].as_str().unwrap_or("");
    SearchStep {
        id: Some(id.to_owned()),
        kind: "image".to_owned(),
        content: info["prompt"].as_str().map(str::to_owned),
        is_complete: Some(!matches!(status, "loading-model" | "queued" | "generating")),
        image: serde_json::from_value(Value::Object(info.clone())).ok(),
        ..SearchStep::default()
    }
}

/// Swaps in a new version of the step `id`. A step that has gone missing is left alone.
fn replace_step(steps: &mut [SearchStep], id: &str, mut step: SearchStep) {
    if let Some(slot) = steps.iter_mut().find(|step| step.id.as_deref() == Some(id)) {
        // As `patchStep` keeps the fields a patch leaves out: the loop's start for the row.
        if let Some(started) = slot.extra.get("startedAt") {
            step.extra
                .entry("startedAt".to_owned())
                .or_insert_with(|| started.clone());
        }
        *slot = step;
    }
}

/// `generate_image` and `view_image` of `app/src/tools/image.ts`, over `sd:generate` and the chat's pictures.
pub struct ImageGroup {
    specs: Vec<ToolSpec>,
    app: AppHandle,
    chat_id: String,
    output: Output,
    /// The chat's pictures; one drawn in this turn joins them.
    images: Vec<ChatImage>,
}

impl ImageGroup {
    /// `ready` is the image engine's, `vision` the chat model's: viewing needs both, drawing only the engine.
    pub fn new(
        app: &AppHandle,
        run: &RunContext,
        output: Output,
        images: Vec<ChatImage>,
        ready: bool,
        vision: bool,
    ) -> Self {
        let specs = parse_specs(include_str!("../../../../shared/tools/image.json"))
            .into_iter()
            .filter(|spec| ready && (spec.name() != "view_image" || vision))
            .collect();
        Self {
            specs,
            app: app.clone(),
            chat_id: run.chat_id.clone(),
            output,
            images,
        }
    }

    fn generate(
        &mut self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        let request_id = request_id();
        let job = match plan_image(
            args,
            &self.output,
            &self.images,
            &self.chat_id,
            &request_id,
            now_ms(),
        ) {
            Ok(job) => job,
            Err(said) => return said,
        };
        let ImageJob {
            request,
            mut info,
            reference,
            target,
        } = job;
        let step_id = ctx.new_id();
        ctx.steps.push(image_step(&step_id, &info));
        ctx.show_steps();

        let cancel = ctx.cancel;
        let result = self.run_job(request, &request_id, cancel, |progress| {
            apply_progress(&mut info, progress);
            replace_step(ctx.steps, &step_id, image_step(&step_id, &info));
            ctx.show_steps();
        });

        let location = if target.is_some() {
            "project"
        } else {
            "created"
        };
        finish_info(&mut info, &result, location, text);
        let mut step = image_step(&step_id, &info);
        if let Some(checkpoint) = result.get("checkpointId") {
            step.extra
                .insert("checkpointId".to_owned(), checkpoint.clone());
            step.filepath = result["path"].as_str().map(str::to_owned);
        }
        replace_step(ctx.steps, &step_id, step);

        let image_id = format!("img_{}", self.images.len() + 1);
        if result["success"] == json!(true) {
            let path = js_text(&result["path"]);
            self.images.push(ChatImage {
                id: image_id.clone(),
                label: info["prompt"].as_str().unwrap_or_default().to_owned(),
                source: match self.output.workspace() {
                    Some(workspace) => ImageSource::Project { workspace, path },
                    None => ImageSource::Created(path),
                },
            });
        }
        let title = info.get("title").and_then(Value::as_str);
        image_result(
            &result,
            &image_id,
            title,
            reference.as_deref(),
            target.as_deref(),
        )
    }

    /// Runs one `sd:generate` job on the app's runtime, passing on its progress, and cancels it once the turn stops.
    fn run_job(
        &self,
        request: Value,
        request_id: &str,
        cancel: &CancelToken,
        mut on_progress: impl FnMut(&Value),
    ) -> Value {
        if cancel.is_aborted() {
            return json!({ "success": false, "code": "E_CANCELLED", "error": "Cancelled" });
        }
        let (progress_sender, progress) = mpsc::channel();
        let wanted = request_id.to_owned();
        let listener = self.app.listen_any("sd:progress", move |event| {
            if let Ok(value) = serde_json::from_str::<Value>(event.payload())
                && value["requestId"] == json!(wanted)
            {
                let _ = progress_sender.send(value);
            }
        });
        let (done_sender, done) = mpsc::channel();
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            let result = crate::ipc::sd::sd_generate(app, vec![request])
                .await
                .unwrap_or_else(|error| json!({ "success": false, "code": "E_FAILED", "error": error.to_string() }));
            let _ = done_sender.send(result);
        });
        let mut cancelled = false;
        let result = loop {
            match done.recv_timeout(POLL) {
                Ok(result) => break result,
                Err(RecvTimeoutError::Disconnected) => {
                    break json!({ "success": false, "code": "E_FAILED", "error": "The image job stopped without an answer." });
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            for event in progress.try_iter() {
                on_progress(&event);
            }
            if !cancelled && cancel.is_aborted() {
                cancelled = true;
                let id = vec![json!(request_id)];
                let _ =
                    tauri::async_runtime::block_on(crate::ipc::sd::sd_cancel(self.app.clone(), id));
            }
        };
        self.app.unlisten(listener);
        result
    }

    fn view(&self, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        let id = args
            .get("id")
            .filter(|id| !id.is_null())
            .map(js_text)
            .unwrap_or_default();
        let id = id.trim();
        let Some(found) = self
            .images
            .iter()
            .find(|image| image.id == id.to_lowercase())
        else {
            return format!("TOOL RESULT (view_image): There is no picture {id} in this chat.");
        };
        let Some(data) = self.pixels_of(&found.source) else {
            return format!(
                "TOOL RESULT (view_image): {} can no longer be read; the file was moved or deleted.",
                found.id
            );
        };
        if !ctx.attach_image(data) {
            return format!(
                "TOOL RESULT (view_image): {}, {} was not sent: this turn's image budget is used up. Answer from what you have seen.",
                found.id, found.label
            );
        }
        format!(
            "TOOL RESULT (view_image): {}, {}. The image follows this message.",
            found.id, found.label
        )
    }

    /// A picture's pixels as base64, or None when the file has gone.
    fn pixels_of(&self, source: &ImageSource) -> Option<String> {
        let strip = |data_url: &str| {
            data_url
                .split_once(',')
                .map_or(data_url, |(_, data)| data)
                .to_owned()
        };
        match source {
            ImageSource::Attached(data_url) => Some(strip(data_url)),
            ImageSource::Project { workspace, path } => {
                let args = vec![json!(workspace), json!(path)];
                let read = tauri::async_runtime::block_on(crate::ipc::files::fs_read(
                    self.app.clone(),
                    args,
                ))
                .ok()?;
                let data_url = read["dataUrl"]
                    .as_str()
                    .filter(|_| read["success"] == json!(true))?;
                (!data_url.is_empty()).then(|| strip(data_url))
            }
            ImageSource::Created(path) => {
                // As the `draggy://images/` route serves it: a bare picture name in the created-files folder.
                let name = path.rsplit(['/', '\\']).next()?;
                crate::engines::sd::created_mime(name).filter(|_| !name.contains(':'))?;
                let data = self
                    .app
                    .state::<AppState>()
                    .storage
                    .data_dir()
                    .to_path_buf();
                let bytes = std::fs::read(crate::ipc::files::created_dir(&data).join(name)).ok()?;
                Some(STANDARD.encode(bytes))
            }
        }
    }
}

impl ToolGroup for ImageGroup {
    fn group(&self) -> &'static str {
        "image"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        if name == "view_image" {
            return self.view(args, ctx);
        }
        self.generate(args, ctx, text)
    }
}

/// `search_library` of `app/src/tools/builtin.ts`, over `library:search`.
pub struct LibraryGroup {
    specs: Vec<ToolSpec>,
    app: AppHandle,
    workspace_id: String,
}

impl LibraryGroup {
    pub fn new(app: &AppHandle, workspace_id: &str) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/library.json")),
            app: app.clone(),
            workspace_id: workspace_id.to_owned(),
        }
    }
}

/// Settles the step with what `library:search` answered and says it for the model.
fn library_result(
    result: &Value,
    query: &str,
    source: Option<&str>,
    step: &mut SearchStep,
    text: &dyn TextLookup,
) -> String {
    if truthy(result.get("unknownSource")).is_some() {
        step.is_complete = Some(true);
        step.kind = "error".to_owned();
        let sources: Vec<String> = result["sources"]
            .as_array()
            .map(|sources| {
                sources
                    .iter()
                    .map(|source| source.as_str().unwrap_or_default().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        let sources = if sources.is_empty() {
            "none".to_owned()
        } else {
            sources.join(", ")
        };
        return format!(
            "TOOL RESULT (search_library): There is no indexed folder called \"{}\". The folders available are: {sources}. Search again without the source argument, or ask the user which folder they mean.",
            source.unwrap_or("undefined")
        );
    }
    if result["success"] != json!(true) {
        step.is_complete = Some(true);
        step.kind = "error".to_owned();
        let error = truthy(result.get("error"))
            .map_or_else(|| "the index is unavailable".to_owned(), js_text);
        return format!("TOOL RESULT (search_library): Failed - {error}.");
    }
    let hits = result["results"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    step.is_complete = Some(true);
    if hits.is_empty() {
        step.content = Some(format!("{} **{query}**", text.text("noLibraryMatches")));
        return format!(
            "TOOL RESULT (search_library): Nothing in the user's document library matches \"{query}\". Say so rather than inventing an answer, and offer to search the web instead."
        );
    }
    step.content = Some(format!(
        "{} **{}**: {query}",
        text.text("libraryMatches"),
        hits.len()
    ));
    step.library_hits = Some(
        hits.iter()
            .map(|hit| {
                let mut extra = Map::from_iter([
                    ("path".to_owned(), hit["path"].clone()),
                    ("score".to_owned(), hit["score"].clone()),
                ]);
                for key in ["id", "line"] {
                    if hit[key].is_number() {
                        extra.insert(key.to_owned(), hit[key].clone());
                    }
                }
                LibraryHit {
                    name: js_text(&hit["name"]),
                    extra,
                }
            })
            .collect(),
    );
    let passages: Vec<String> = hits
        .iter()
        .enumerate()
        .map(|(index, hit)| {
            let line = hit["line"]
                .as_u64()
                .filter(|line| *line > 0)
                .map(|line| format!(" (line {line})"))
                .unwrap_or_default();
            let heading = truthy(hit.get("heading"))
                .map(|heading| format!(": {}", js_text(heading)))
                .unwrap_or_default();
            format!(
                "[Passage #{}] {}{line}{heading}\n{}",
                index + 1,
                js_text(&hit["name"]),
                js_text(&hit["text"])
            )
        })
        .collect();
    format!(
        "TOOL RESULT (search_library):\n{}\n\nAnswer from these passages. Cite each fact with its passage number in brackets, like [1], and name the file it came from. If they do not contain the answer, say so.",
        passages.join("\n\n")
    )
}

impl ToolGroup for LibraryGroup {
    fn group(&self) -> &'static str {
        "library"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        let query = js_text(&args["query"]);
        let source = truthy(args.get("source")).map(js_text);
        let step_id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(step_id.clone()),
            kind: "library".to_owned(),
            content: Some(format!("{} **{query}**", text.text("searchingLibrary"))),
            is_complete: Some(false),
            ..SearchStep::default()
        });
        ctx.show_steps();
        let mut options = Map::new();
        set(&mut options, "source", source.clone().map(Value::from));
        set(
            &mut options,
            "workspaceId",
            (!self.workspace_id.is_empty()).then(|| json!(self.workspace_id)),
        );
        let args = vec![
            json!(query),
            json!(LIBRARY_PASSAGES),
            Value::Null,
            Value::Object(options),
        ];
        let result =
            tauri::async_runtime::block_on(crate::ipc::library::search(self.app.clone(), args))
                .unwrap_or_else(|error| json!({ "success": false, "error": error.to_string() }));
        let mut scratch = SearchStep::default();
        let step = ctx
            .steps
            .iter_mut()
            .find(|step| step.id.as_deref() == Some(step_id.as_str()))
            .unwrap_or(&mut scratch);
        library_result(&result, &query, source.as_deref(), step, text)
    }
}

/// Prints PDFs through the app's webview, as the window's `create-file` does.
pub struct AppPdfWriter(pub AppHandle);

impl PdfWriter for AppPdfWriter {
    fn write_pdf(&mut self, path: &Path, content: &str) -> Result<(), String> {
        tauri::async_runtime::block_on(crate::ipc::pdf_writer::write_pdf(&self.0, path, content))
    }
}

/// `create_file` writing where the window's does: the chat's own folder, else the created-files folder. None in a
/// project, where the model writes with `write_file` instead.
pub fn documents_group(app: &AppHandle, output: &Output) -> Option<DocumentsGroup> {
    let data = app.state::<AppState>().storage.data_dir().to_path_buf();
    let (folder, in_chat_folder) = match output {
        Output::Project(_) => return None,
        Output::ChatFolder(chat) => (
            crate::ipc::files::chat_dir(&data.join("chats"), chat)?,
            true,
        ),
        Output::Created => (crate::ipc::files::created_dir(&data), false),
    };
    Some(
        DocumentsGroup::new(folder, in_chat_folder)
            .with_pdf_writer(Box::new(AppPdfWriter(app.clone()))),
    )
}

/// The chat's videos, `v1`, `v2`… in order of first appearance, with the metadata their references carry.
pub fn chat_videos(messages: &[Message]) -> Vec<ChatVideo> {
    let mut videos: Vec<ChatVideo> = Vec::new();
    for attachment in messages
        .iter()
        .flat_map(|message| message.attachments.iter().flatten())
    {
        let Some((hash, name, _)) = video_ref_of(attachment) else {
            continue;
        };
        if videos.iter().any(|video| video.hash == hash) {
            continue;
        }
        let stored = attachment.content.strip_prefix(VIDEO_REF_PREFIX);
        let meta = stored
            .and_then(|json| serde_json::from_str::<Value>(json).ok())
            .and_then(|reference| serde_json::from_value(reference["meta"].clone()).ok());
        videos.push(ChatVideo {
            id: format!("v{}", videos.len() + 1),
            hash,
            name,
            meta,
        });
    }
    videos
}

/// The video tools over the app's own store: the chat database and the app's ffmpeg. An index is built by the job
/// the window starts too, so both see one build and its progress.
pub struct AppVideo {
    app: AppHandle,
    opened: Option<MediaVideoBackend>,
}

impl AppVideo {
    pub fn new(app: &AppHandle) -> Self {
        Self {
            app: app.clone(),
            opened: None,
        }
    }

    fn backend(&mut self) -> Result<&mut MediaVideoBackend, String> {
        if self.opened.is_none() {
            let storage = self
                .app
                .state::<AppState>()
                .storage
                .handle()
                .ok_or_else(|| "The chat database is not open.".to_owned())?;
            let resources = self.app.path().resource_dir().ok();
            let paths = crate::ipc::video::ffmpeg_paths(resources.as_deref())
                .map_err(|error| error.to_string())?;
            let runtime = tauri::async_runtime::handle().inner().clone();
            self.opened = Some(MediaVideoBackend::new(storage, paths, runtime));
        }
        self.opened
            .as_mut()
            .ok_or_else(|| "The video store did not open.".to_owned())
    }
}

impl VideoBackend for AppVideo {
    fn index(&mut self, hash: &str) -> Option<VideoIndex> {
        if let Some(index) = self.stored_index(hash) {
            return Some(index);
        }
        let request = vec![json!({ "hash": hash })];
        tauri::async_runtime::block_on(crate::ipc::video::start_index(
            self.app.clone(),
            request.clone(),
        ))
        .ok()?;
        let until = Instant::now() + VIDEO_INDEX_WAIT;
        while Instant::now() < until {
            let state = tauri::async_runtime::block_on(crate::ipc::video::index_status(
                self.app.clone(),
                request.clone(),
            ))
            .ok()?;
            if state["state"]["status"] != json!("running") {
                break;
            }
            std::thread::sleep(INDEX_POLL);
        }
        self.stored_index(hash)
    }

    fn stored_index(&mut self, hash: &str) -> Option<VideoIndex> {
        self.backend().ok()?.stored_index(hash)
    }

    fn import(&mut self, path: &Path) -> Result<ImportedVideo, String> {
        self.backend()?.import(path)
    }

    fn frames(&mut self, hash: &str, times: &[f64], grid: bool) -> Result<Frames, String> {
        self.backend()?.frames(hash, times, grid)
    }

    fn frame(&mut self, hash: &str, time_s: f64) -> Result<Frame, String> {
        self.backend()?.frame(hash, time_s)
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::resume::StepImage;
    use draggy_agent::task_manager::Attachment;
    use draggy_agent_tools::EnglishText;

    use super::*;

    /// `patchStep` in image.ts keeps the row's own fields, so the start the loop gave it survives each progress report.
    #[test]
    fn a_progress_report_keeps_when_the_picture_s_row_started() {
        let info = json!({ "prompt": "a fox", "status": "loading-model" })
            .as_object()
            .cloned()
            .expect("an object");
        let mut shown = image_step("s1", &info);
        shown.extra.insert("startedAt".to_owned(), json!(1_000.0));
        let mut steps = vec![shown];
        replace_step(&mut steps, "s1", image_step("s1", &info));
        assert_eq!(steps[0].extra.get("startedAt"), Some(&json!(1_000.0)));
    }

    fn picture(id: &str, source: ImageSource) -> ChatImage {
        ChatImage {
            id: id.to_owned(),
            label: "a fox".to_owned(),
            source,
        }
    }

    #[test]
    fn output_follows_the_folder_rules() {
        assert_eq!(
            Output::of(true, true, "", "c1"),
            Output::Project("default".to_owned())
        );
        assert_eq!(
            Output::of(false, true, "w", "c1"),
            Output::ChatFolder("c1".to_owned())
        );
        assert_eq!(Output::of(false, true, "w", ""), Output::Created);
        assert_eq!(
            Output::ChatFolder("c1".to_owned()).workspace().as_deref(),
            Some("chat:c1")
        );
    }

    #[test]
    fn numbers_read_as_number_arg_does() {
        assert_eq!(number_arg(Some(&json!(512))), Some(512.0));
        assert_eq!(number_arg(Some(&json!(" 64 "))), Some(64.0));
        assert_eq!(number_arg(Some(&json!(""))), None);
        assert_eq!(number_arg(Some(&json!(null))), None);
        assert_eq!(number_arg(Some(&json!("big"))), None);
        assert_eq!(js_number(512.0), json!(512));
    }

    #[test]
    fn a_project_picture_goes_to_its_default_path() {
        let args = json!({ "prompt": " A Café, at night ", "width": "768", "overwrite": "true", "title": "  Night  " });
        let job = plan_image(&args, &Output::Project("w1".to_owned()), &[], "c1", "r1", 7).unwrap();
        assert_eq!(
            job.target.as_deref(),
            Some("assets/generated/a-cafe-at-night.png")
        );
        assert_eq!(
            job.request,
            json!({
                "requestId": "r1",
                "prompt": "A Café, at night",
                "width": 768,
                "fitModel": true,
                "destination": {
                    "kind": "project", "workspaceId": "w1", "path": "assets/generated/a-cafe-at-night.png",
                    "chatId": "c1", "overwrite": true
                },
            })
        );
        assert_eq!(job.info["title"], json!("Night"));
        assert_eq!(job.info["imageId"], json!("img_1"));
    }

    #[test]
    fn a_reference_starts_from_its_picture_with_the_low_strength() {
        let images = [picture(
            "img_1",
            ImageSource::Created("/data/created_files/fox.png".to_owned()),
        )];
        let args = json!({ "prompt": "fox", "reference_image": " IMG_1 " });
        let job = plan_image(&args, &Output::Created, &images, "c1", "r1", 0).unwrap();
        assert_eq!(
            job.request["init"],
            json!({ "kind": "created", "path": "/data/created_files/fox.png" })
        );
        assert_eq!(job.request["strength"], json!(0.35));
        assert_eq!(job.request["destination"], json!({ "kind": "chat" }));
        assert_eq!(job.reference.as_deref(), Some("img_1"));

        let missing = plan_image(
            &json!({ "prompt": "x", "reference_image": "img_9" }),
            &Output::Created,
            &images,
            "c",
            "r",
            0,
        );
        assert_eq!(
            missing.unwrap_err(),
            "TOOL RESULT (generate_image): There is no picture img_9 in this chat. Pictures: img_1."
        );
        let none = plan_image(
            &json!({ "prompt": "x", "reference_image": "img_1" }),
            &Output::Created,
            &[],
            "c",
            "r",
            0,
        );
        assert!(
            none.unwrap_err()
                .ends_with(" No picture has been made or attached yet.")
        );
    }

    #[test]
    fn progress_and_the_end_shape_the_step() {
        let mut info = Map::from_iter([
            ("prompt".to_owned(), json!("fox")),
            ("status".to_owned(), json!("loading-model")),
        ]);
        apply_progress(&mut info, &json!({ "status": "queued" }));
        assert_eq!(
            (info["status"].clone(), info["queuePosition"].clone()),
            (json!("queued"), json!(0))
        );
        assert_eq!(image_step("s1", &info).is_complete, Some(false));
        apply_progress(&mut info, &json!({ "status": "generating" }));
        assert!(!info.contains_key("queuePosition"));

        let done = json!({ "success": true, "path": "/p/fox.png", "width": 512, "height": 512, "seed": 4 });
        finish_info(&mut info, &done, "created", &EnglishText);
        let step = image_step("s1", &info);
        assert_eq!(step.is_complete, Some(true));
        let image: StepImage = step.image.unwrap();
        assert_eq!(
            (image.status.as_str(), image.path.as_deref()),
            ("done", Some("/p/fox.png"))
        );
        assert_eq!(image.extra["location"], json!("created"));
    }

    #[test]
    fn failures_read_as_the_window_words_them() {
        let memory = json!({ "success": false, "code": "E_VRAM", "params": { "needGB": "6.5" } });
        assert_eq!(
            image_failure(&memory, &EnglishText),
            "imageErrorMemory [engineErrorLink](https://docs.draggy.org/error#image-out-of-memory)"
        );
        struct Words;
        impl TextLookup for Words {
            fn text(&self, key: &str) -> String {
                match key {
                    "imageErrorPath" => "That path cannot be used: {reason}",
                    "imageErrorFailed" => "The image engine could not draw this: {reason}{missing}",
                    other => other,
                }
                .to_owned()
            }
        }
        let path = json!({ "code": "E_PATH", "error": "outside" });
        assert_eq!(
            image_failure(&path, &Words),
            "That path cannot be used: outside"
        );
        let odd = json!({ "code": "E_ODD", "error": " broke " });
        assert_eq!(
            image_failure(&odd, &Words),
            "The image engine could not draw this: broke"
        );
    }

    #[test]
    fn results_are_the_reference_sentences() {
        let saved = json!({ "success": true, "path": "/p/fox.png", "width": 512, "height": 768, "seed": 9, "referenceDropped": true });
        assert_eq!(
            image_result(&saved, "img_2", None, Some("img_1"), None),
            format!(
                "TOOL RESULT (generate_image): Saved /p/fox.png as img_2 (512x768, seed 9). The user can already see the picture; do not describe it as if they cannot. To show it in your answer, put {{image}}img_2|A short title{{image}} on a line of its own.{}",
                dropped_notice("img_1")
            )
        );
        let exists =
            json!({ "success": false, "code": "E_EXISTS", "error": "fox.png already exists" });
        assert_eq!(
            image_result(&exists, "img_1", None, None, Some("art/fox.png")),
            "TOOL RESULT (generate_image): art/fox.png already exists. Choose another path, or set overwrite to true only if the user asked to replace it."
        );
        assert_eq!(
            image_result(
                &json!({ "success": false, "code": "E_BUSY" }),
                "img_1",
                None,
                None,
                None
            ),
            "TOOL RESULT (generate_image): Failed - E_BUSY"
        );
        assert_eq!(
            image_result(
                &json!({ "success": false, "code": "E_CANCELLED" }),
                "img_1",
                None,
                None,
                None
            ),
            "TOOL RESULT (generate_image): The user stopped the image before it was finished."
        );
    }

    #[test]
    fn chat_pictures_are_numbered_attachments_first() {
        let done = SearchStep {
            kind: "image".to_owned(),
            image: Some(StepImage {
                status: "done".to_owned(),
                prompt: "a fox".to_owned(),
                path: Some("art/fox.png".to_owned()),
                extra: Map::from_iter([("location".to_owned(), json!("project"))]),
            }),
            ..SearchStep::default()
        };
        let message = Message {
            attachments: Some(vec![
                Attachment {
                    name: "cat.png".to_owned(),
                    kind: "image/png".to_owned(),
                    content: "QUJD".to_owned(),
                },
                Attachment {
                    name: "notes.txt".to_owned(),
                    kind: "text/plain".to_owned(),
                    content: "hi".to_owned(),
                },
            ]),
            steps: Some(vec![done]),
            ..Message::default()
        };
        let images = chat_images(&[message]);
        assert_eq!(
            images,
            [
                ChatImage {
                    id: "img_1".to_owned(),
                    label: "cat.png".to_owned(),
                    source: ImageSource::Attached("data:image/png;base64,QUJD".to_owned())
                },
                ChatImage {
                    id: "img_2".to_owned(),
                    label: "a fox".to_owned(),
                    source: ImageSource::Project {
                        workspace: "default".to_owned(),
                        path: "art/fox.png".to_owned()
                    }
                },
            ]
        );
    }

    #[test]
    fn library_answers_carry_the_passages_and_the_hits() {
        let found = json!({ "success": true, "results": [
            { "name": "a.md", "path": "/d/a.md", "score": 0.9, "heading": "Terms", "text": "Due in May." },
            { "name": "b.md", "path": "/d/b.md", "score": 0.5, "heading": null, "text": "Paid." }
        ]});
        let mut step = SearchStep::default();
        let said = library_result(&found, "deadline", None, &mut step, &EnglishText);
        assert_eq!(
            said,
            "TOOL RESULT (search_library):\n[Passage #1] a.md: Terms\nDue in May.\n\n[Passage #2] b.md\nPaid.\n\nAnswer from these passages. Cite each fact with its passage number in brackets, like [1], and name the file it came from. If they do not contain the answer, say so."
        );
        assert_eq!(
            step.content.as_deref(),
            Some("libraryMatches **2**: deadline")
        );
        assert_eq!(step.library_hits.as_ref().map(Vec::len), Some(2));

        let unknown =
            json!({ "success": true, "results": [], "unknownSource": true, "sources": [] });
        let mut step = SearchStep::default();
        assert_eq!(
            library_result(&unknown, "x", Some("Work"), &mut step, &EnglishText),
            "TOOL RESULT (search_library): There is no indexed folder called \"Work\". The folders available are: none. Search again without the source argument, or ask the user which folder they mean."
        );
        assert_eq!(step.kind, "error");
        let mut step = SearchStep::default();
        assert_eq!(
            library_result(
                &json!({ "success": false }),
                "x",
                None,
                &mut step,
                &EnglishText
            ),
            "TOOL RESULT (search_library): Failed - the index is unavailable."
        );
        let mut step = SearchStep::default();
        assert!(library_result(&json!({ "success": true, "results": [] }), "x", None, &mut step, &EnglishText)
            .starts_with("TOOL RESULT (search_library): Nothing in the user's document library matches \"x\"."));
    }

    /// shared/fixtures/tools/library-citations.json, also run against builtin.ts.
    #[test]
    fn library_citations_follow_the_shared_fixture() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/library-citations.json"
        ))
        .expect("the fixture parses");
        for case in fixture["cases"].as_array().expect("cases") {
            let (input, expected) = (&case["input"], &case["expected"]);
            let mut step = SearchStep::default();
            let said = library_result(
                &input["reply"],
                input["query"].as_str().unwrap_or_default(),
                None,
                &mut step,
                &EnglishText,
            );
            assert_eq!(
                said,
                expected["output"].as_str().unwrap_or_default(),
                "{}",
                case["name"]
            );
            assert_eq!(step.content.as_deref(), expected["content"].as_str());
            assert_eq!(
                serde_json::to_value(&step.library_hits).expect("hits serialize"),
                expected["libraryHits"],
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn chat_videos_keep_their_full_metadata() {
        let hash = "a".repeat(64);
        let meta = json!({ "duration_s": 4.0, "fps": 30.0, "width": 640, "height": 360, "codec": "h264",
            "rotation": 0, "has_audio": true, "frame_count_estimate": 120 });
        let content = format!(
            "{VIDEO_REF_PREFIX}{}",
            json!({ "kind": "video", "hash": hash, "name": "clip.mp4", "meta": meta })
        );
        let clip = Attachment {
            name: "clip.mp4".to_owned(),
            kind: "video/mp4".to_owned(),
            content,
        };
        let message = Message {
            attachments: Some(vec![clip.clone(), clip]),
            ..Message::default()
        };
        let videos = chat_videos(&[message]);
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].id, "v1");
        assert!(videos[0].meta.as_ref().is_some_and(|meta| meta.has_audio));
    }
}
