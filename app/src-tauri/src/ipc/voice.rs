//! Handlers for the voice channels: talking with Draggy on this machine's CPU. The engines live in `draggy_voice`;
//! nothing is loaded until `voice:open`, and `voice:close` frees it all. No log line holds words or sound.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_models::download::{Cancel, ReqwestClient};
use draggy_voice::download::{DownloadError, download_all};
use draggy_voice::engine::EngineError;
use draggy_voice::event::{EventSink, VoiceEvent};
use draggy_voice::hearing::Situation;
use draggy_voice::manifest::{self, DEFAULT_VOICE};
use draggy_voice::mouth::{Previews, speak_whole};
use draggy_voice::session::{VoiceSession, installed_voice};
use draggy_voice::{SPEECH_RATE, native};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use super::{IpcError, Registry};
use crate::AppState;

const FOLDER: &str = "voice";
const SCOPE: &str = "voice";
/// The speaking library sets this for the whole process. A command the user runs must not inherit it.
const THREADS_VARIABLE: &str = "RAYON_NUM_THREADS";
const NOT_OPEN: &str = "Voice is not open.";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "voice:status" => status);
    register!(registry, "voice:download" => download);
    register!(registry, "voice:cancel-download" => cancel_download);
    register!(registry, "voice:open" => open);
    register!(registry, "voice:close" => close);
    register!(registry, "voice:feed" => feed);
    register!(registry, "voice:commit" => commit);
    register!(registry, "voice:reset-hearing" => reset_hearing);
    register!(registry, "voice:speak-start" => speak_start);
    register!(registry, "voice:speak-push" => speak_push);
    register!(registry, "voice:speak-flush" => speak_flush);
    register!(registry, "voice:speak-stop" => speak_stop);
    register!(registry, "voice:playback-progress" => playback_progress);
    register!(registry, "voice:voices" => voices);
    register!(registry, "voice:set-voice" => set_voice);
    register!(registry, "voice:preview" => preview);
}

struct Download {
    cancel: Cancel,
    loaded: Arc<AtomicU64>,
}

/// Hands freed memory back when it goes, so it is declared to go after the models.
struct ReturnsMemory;

impl Drop for ReturnsMemory {
    fn drop(&mut self) {
        give_memory_back();
    }
}

/// An open session. Whoever lets go of it last frees the models, then the memory they took.
struct OpenSession {
    session: VoiceSession,
    _memory: ReturnsMemory,
}

impl std::ops::Deref for OpenSession {
    type Target = VoiceSession;

    fn deref(&self) -> &VoiceSession {
        &self.session
    }
}

/// The one voice session of the app, its files, and the download of them. Made empty: no model is loaded.
pub struct VoiceManager {
    root: PathBuf,
    /// Held while models load or are freed, so an open, a close and a preview never overlap.
    lifecycle: tokio::sync::Mutex<()>,
    session: Mutex<Option<Arc<OpenSession>>>,
    active_voice: Mutex<String>,
    previews: Previews,
    download: Mutex<Option<Download>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl VoiceManager {
    pub fn new(data_dir: &std::path::Path) -> Self {
        Self {
            root: data_dir.join(FOLDER),
            lifecycle: tokio::sync::Mutex::default(),
            session: Mutex::default(),
            active_voice: Mutex::new(DEFAULT_VOICE.to_owned()),
            previews: Previews::default(),
            download: Mutex::default(),
        }
    }

    fn session(&self) -> Option<Arc<OpenSession>> {
        lock(&self.session).clone()
    }

    fn active_voice(&self) -> String {
        lock(&self.active_voice).clone()
    }

    fn status(&self) -> Value {
        let missing = manifest::missing_files(&self.root);
        let present = manifest::present_bytes(&self.root);
        let loaded = lock(&self.download)
            .as_ref()
            .map(|download| download.loaded.load(Ordering::Relaxed));
        json!({
            "supported": native::is_supported(),
            "installed": missing.is_empty(),
            "downloading": loaded.is_some(),
            "active": self.session().is_some(),
            "totalBytes": manifest::total_bytes(),
            "downloadedBytes": loaded.unwrap_or(0).max(present),
            "missingFiles": missing,
            "voices": manifest::installed_voices(&self.root),
            "defaultVoice": DEFAULT_VOICE,
            "activeVoice": self.active_voice(),
            "modelsDir": self.root,
        })
    }

    fn voices(&self) -> Value {
        json!({
            "voices": manifest::installed_voices(&self.root),
            "active": self.active_voice(),
            "default": DEFAULT_VOICE,
        })
    }

    /// Switches the voice, for an open session from its next sentence on. Only an installed voice is taken.
    fn set_voice(&self, voice: &str) -> Result<String, EngineError> {
        let voice = installed_voice(voice, &manifest::installed_voices(&self.root))?;
        if let Some(session) = self.session() {
            session.set_voice(&voice)?;
        }
        Ok(std::mem::replace(&mut lock(&self.active_voice), voice))
    }

    /// Stops a download and ends the session, which frees its models. Safe to call when there is neither.
    pub fn shutdown(&self) {
        self.cancel_download();
        drop(lock(&self.session).take());
    }

    fn cancel_download(&self) {
        if let Some(download) = &*lock(&self.download) {
            download.cancel.cancel();
        }
    }

    /// Takes the one download slot, or None when a download is running.
    fn begin_download(&self) -> Option<(Cancel, Arc<AtomicU64>)> {
        let mut slot = lock(&self.download);
        if slot.is_some() {
            return None;
        }
        let (cancel, loaded) = (Cancel::new(), Arc::<AtomicU64>::default());
        *slot = Some(Download {
            cancel: cancel.clone(),
            loaded: Arc::clone(&loaded),
        });
        Some((cancel, loaded))
    }

    fn end_download(&self) {
        *lock(&self.download) = None;
    }
}

/// Ends the session, if there is one, and frees its models. An open under way finishes first, then ends too.
async fn close_session(app: &AppHandle) -> Result<(), IpcError> {
    let manager = manager(app);
    let _alone = manager.lifecycle.lock().await;
    let session = lock(&manager.session).take();
    if let Some(session) = session {
        // Its threads finish the step they are in first, which takes too long for this thread.
        tauri::async_runtime::spawn_blocking(move || drop(session))
            .await
            .map_err(|error| IpcError::Failed(error.to_string()))?;
        app.state::<AppState>().diag.info(SCOPE, "closed", None);
    }
    Ok(())
}

/// The allocator keeps what the models freed, hundreds of megabytes, until it is asked for it. Windows gives it back
/// by itself.
fn give_memory_back() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone and a goal of 0 ask every zone for all the free memory it can spare.
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim takes no pointer and only touches memory that is free.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The main page is loading: the one before it is gone, and never said it was done with its session.
pub fn page_started(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = close_session(&app).await {
            tracing::warn!(target: "voice", %error, "session of the page before not closed");
        }
    });
}

fn manager(app: &AppHandle) -> Arc<VoiceManager> {
    Arc::clone(&app.state::<AppState>().voice)
}

fn failed(error: impl std::fmt::Display) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

/// The first argument as `T`. The reason it does not fit is left out: it could quote what was said.
fn request<T: DeserializeOwned>(args: Vec<Value>) -> Result<T, IpcError> {
    let first = args.into_iter().next().unwrap_or_else(|| json!({}));
    serde_json::from_value(first)
        .map_err(|_| IpcError::Failed("the voice call has bad arguments".to_owned()))
}

/// Base64 of little-endian f32 samples.
fn decode_pcm(text: &str) -> Result<Vec<f32>, IpcError> {
    let bad = || IpcError::Failed("the sound is not base64 of f32 samples".to_owned());
    let bytes = STANDARD.decode(text).map_err(|_| bad())?;
    let (samples, rest) = bytes.as_chunks::<4>();
    if !rest.is_empty() {
        return Err(bad());
    }
    Ok(samples.iter().copied().map(f32::from_le_bytes).collect())
}

/// Sends events to the main window only: they hold what the user said. The log gets their numbers.
fn event_sink(app: &AppHandle) -> EventSink {
    let app = app.clone();
    Arc::new(move |event: VoiceEvent| {
        log_event(&app, &event);
        let channel = event.channel();
        if let Err(error) = app.emit_to("main", channel, event) {
            tracing::warn!(target: "voice", channel, %error, "event not delivered");
        }
    })
}

fn log_event(app: &AppHandle, event: &VoiceEvent) {
    let diag = &app.state::<AppState>().diag;
    if let Some((message, data)) = log_line(event) {
        let failed = matches!(
            event,
            VoiceEvent::EngineFailed { .. }
                | VoiceEvent::TtsDone {
                    error_kind: Some(_),
                    ..
                }
        );
        if failed {
            diag.warn(SCOPE, message, Some(data));
        } else {
            diag.info(SCOPE, message, Some(data));
        }
    }
}

/// What the log says of an event: lengths, counts and error names, never words.
fn log_line(event: &VoiceEvent) -> Option<(&'static str, Value)> {
    match event {
        VoiceEvent::BargeIn(stopped) => Some((
            "interrupted",
            json!({ "playedS": stopped.interrupted_at_s, "wordsHeard": stopped.words_heard }),
        )),
        VoiceEvent::Utterance {
            text,
            duration_s,
            transcribe_ms,
            turn_ms,
            ended,
            ..
        } => Some((
            "utterance",
            json!({
                "durationS": duration_s,
                "transcribeMs": transcribe_ms,
                "turnMs": turn_ms,
                "ended": ended,
                "words": text.split_whitespace().count(),
            }),
        )),
        VoiceEvent::TtsDone {
            total_duration_s,
            error_kind,
            ..
        } => Some((
            "speech done",
            json!({ "durationS": total_duration_s, "error": error_kind }),
        )),
        VoiceEvent::EngineFailed { stage, kind } => Some((
            "engine failed",
            json!({ "stage": format!("{stage:?}"), "error": kind }),
        )),
        VoiceEvent::HearingState { .. } | VoiceEvent::TtsFrames { .. } => None,
    }
}

async fn status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(manager(&app).status())
}

/// Fetches the missing files. The answer comes when the download ends; progress goes out as events meanwhile.
async fn download(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let manager = manager(&app);
    let diag = Arc::clone(&app.state::<AppState>().diag);
    if !native::is_supported() {
        return Ok(failed("This computer's processor cannot run local voice."));
    }
    let Some((cancel, loaded)) = manager.begin_download() else {
        return Ok(failed("The voice files are already downloading."));
    };
    let on_progress = |progress: draggy_voice::download::Progress| {
        loaded.store(progress.loaded, Ordering::Relaxed);
        if let Err(error) = app.emit_to("main", "voice:download-progress", progress) {
            tracing::warn!(target: "voice", %error, "progress not delivered");
        }
    };
    let result = match ReqwestClient::new() {
        Ok(client) => download_all(&client, &manager.root, &cancel, &on_progress).await,
        Err(error) => Err(DownloadError::Network(error.to_string())),
    };
    manager.end_download();
    Ok(match result {
        Ok(()) => {
            diag.info(SCOPE, "files ready", None);
            json!({ "success": true })
        }
        Err(DownloadError::Cancelled) => {
            diag.info(SCOPE, "download cancelled", None);
            json!({ "success": false, "cancelled": true })
        }
        Err(error) => {
            diag.warn(
                SCOPE,
                "download failed",
                Some(json!({ "error": error.kind() })),
            );
            failed(error)
        }
    })
}

async fn cancel_download(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    manager(&app).cancel_download();
    Ok(json!({ "success": true }))
}

#[derive(Default, Deserialize)]
struct OpenRequest {
    voice: Option<String>,
}

/// Loads the models and starts listening. Safe to call when voice is open: it only switches the voice then.
async fn open(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let asked: OpenRequest = request(args)?;
    let manager = manager(&app);
    let diag = Arc::clone(&app.state::<AppState>().diag);
    let _alone = manager.lifecycle.lock().await;
    if manager.session().is_none() && !manifest::missing_files(&manager.root).is_empty() {
        return Ok(failed("The voice files are not downloaded yet."));
    }
    if let Some(voice) = &asked.voice
        && let Err(error) = manager.set_voice(voice)
    {
        return Ok(failed(error));
    }
    let voices = manifest::installed_voices(&manager.root);
    let active_voice = manager.active_voice();
    if manager.session().is_none() {
        draggy_tools::spawn::withhold_from_children(THREADS_VARIABLE);
        let begun = Instant::now();
        let (root, voices, voice) = (manager.root.clone(), voices.clone(), active_voice.clone());
        let sink = event_sink(&app);
        let started = tauri::async_runtime::spawn_blocking(move || {
            VoiceSession::start(native::load(&root)?, voices, &voice, sink)
        })
        .await
        .map_err(|error| IpcError::Failed(error.to_string()))?;
        match started {
            Ok(session) => {
                *lock(&manager.session) = Some(Arc::new(OpenSession {
                    session,
                    _memory: ReturnsMemory,
                }))
            }
            Err(error) => {
                diag.warn(SCOPE, "open failed", Some(json!({ "error": error.kind })));
                return Ok(failed(error));
            }
        }
        diag.info(
            SCOPE,
            "opened",
            Some(json!({ "ms": begun.elapsed().as_millis() as u64, "voice": active_voice })),
        );
    }
    Ok(json!({
        "success": true,
        "sampleRate": SPEECH_RATE,
        "voices": voices,
        "activeVoice": active_voice,
        "defaultVoice": DEFAULT_VOICE,
        "hearingThreads": native::hearing_threads(),
        "ttsThreads": native::SPEAKING_THREADS,
    }))
}

async fn close(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    close_session(&app).await?;
    Ok(json!({ "success": true }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FeedRequest {
    pcm_base64: String,
    #[serde(default)]
    assistant_speaking: bool,
    #[serde(default)]
    barge_in_enabled: bool,
    push_to_talk_active: Option<bool>,
}

/// Takes microphone sound, 16 kHz mono. It runs here rather than on another thread so batches keep their order.
async fn feed(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(session) = manager(&app).session() else {
        // Said as an error, or a conversation without a session would look like one that is listening.
        return Err(IpcError::Failed(NOT_OPEN.to_owned()));
    };
    let sound: FeedRequest = request(args)?;
    let heard = session.feed(
        &decode_pcm(&sound.pcm_base64)?,
        Situation {
            assistant_speaking: sound.assistant_speaking,
            barge_in_enabled: sound.barge_in_enabled,
            push_to_talk: sound.push_to_talk_active.unwrap_or(false),
        },
    );
    Ok(json!({ "prob": heard.probability, "speaking": heard.speaking }))
}

async fn commit(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let session = manager(&app).session();
    let is_pending = session.as_ref().is_some_and(|session| session.commit());
    Ok(json!({ "success": session.is_some(), "pending": is_pending }))
}

async fn reset_hearing(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let session = manager(&app).session();
    if let Some(session) = &session {
        session.reset_hearing();
    }
    Ok(json!({ "success": session.is_some() }))
}

/// The renderer counts its turns in numbers; from here on an id is only compared, so it is kept as text.
fn turn_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum TurnId {
        Number(u64),
        Text(String),
    }
    Ok(match TurnId::deserialize(deserializer)? {
        TurnId::Number(number) => number.to_string(),
        TurnId::Text(text) => text,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpeakRequest {
    #[serde(deserialize_with = "turn_id")]
    turn_id: String,
    voice: Option<String>,
    rate: Option<f64>,
    #[serde(default)]
    text: String,
    played_s: Option<f64>,
    interrupted: Option<bool>,
}

async fn speak_start(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let turn: SpeakRequest = request(args)?;
    let Some(session) = manager(&app).session() else {
        return Ok(failed(NOT_OPEN));
    };
    // The renderer plays at this rate; here it only matters for guessing what was heard.
    let rate = turn.rate.unwrap_or(1.0).clamp(0.25, 4.0);
    Ok(
        match session.speak_start(&turn.turn_id, turn.voice.as_deref(), rate) {
            Ok(()) => json!({ "success": true }),
            Err(error) => failed(error),
        },
    )
}

/// Adds text to a turn: whole sentences, spoken as soon as they come.
async fn speak_push(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let turn: SpeakRequest = request(args)?;
    let Some(session) = manager(&app).session() else {
        return Ok(failed(NOT_OPEN));
    };
    if session.speak_push(&turn.turn_id, &turn.text) {
        Ok(json!({ "success": true }))
    } else {
        Ok(failed("This turn is no longer speaking."))
    }
}

async fn speak_flush(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let turn: SpeakRequest = request(args)?;
    let flushed = manager(&app)
        .session()
        .is_some_and(|session| session.speak_flush(&turn.turn_id));
    Ok(json!({ "success": flushed }))
}

async fn speak_stop(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let turn: SpeakRequest = request(args)?;
    let stopped = match manager(&app).session() {
        Some(session) => session.speak_stop(&turn.turn_id, turn.played_s, turn.interrupted),
        None => draggy_voice::event::StoppedTurn {
            turn_id: turn.turn_id,
            ..Default::default()
        },
    };
    serde_json::to_value(stopped).map_err(|error| IpcError::Failed(error.to_string()))
}

async fn playback_progress(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let turn: SpeakRequest = request(args)?;
    if let Some(session) = manager(&app).session()
        && let Some(played_s) = turn.played_s
    {
        session.note_played(&turn.turn_id, played_s);
    }
    Ok(Value::Null)
}

async fn voices(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(manager(&app).voices())
}

async fn set_voice(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let voice: String = request(args)?;
    Ok(match manager(&app).set_voice(&voice) {
        Ok(previous) => {
            app.state::<AppState>().diag.info(
                SCOPE,
                "voice changed",
                Some(json!({ "voice": voice })),
            );
            json!({ "success": true, "voice": voice, "previous": previous })
        }
        Err(error) => failed(error),
    })
}

#[derive(Deserialize)]
struct PreviewRequest {
    voice: String,
    text: String,
}

/// Speaks a sample. Without an open session the voice is loaded for it alone and freed right after. A newer sample ends
/// this one, which may be one the person already stopped.
async fn preview(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let PreviewRequest { voice, text } = request(args)?;
    let manager = manager(&app);
    if let Err(error) = installed_voice(&voice, &manifest::installed_voices(&manager.root)) {
        return Ok(failed(error));
    }
    // Before the wait: the sample made now gives up its place for this one.
    let is_wanted = manager.previews.begin();
    // Read once any opening is over, or a sample asked for meanwhile would load the voice a second time.
    let alone = manager.lifecycle.lock().await;
    let open_session = manager.session();
    let _alone = open_session.is_none().then_some(alone);
    let root = manager.root.clone();
    draggy_tools::spawn::withhold_from_children(THREADS_VARIABLE);
    let made = tauri::async_runtime::spawn_blocking(move || match open_session {
        Some(session) => session.preview(&voice, &text, is_wanted),
        None => {
            let _memory = ReturnsMemory;
            let mut synthesizer = native::load_synthesizer(&root)?;
            speak_whole(synthesizer.as_mut(), &text, &voice, &is_wanted)
        }
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(match made {
        Ok(pcm) => json!({ "success": true, "pcm": pcm, "sampleRate": SPEECH_RATE }),
        Err(error) => {
            app.state::<AppState>().diag.warn(
                SCOPE,
                "preview failed",
                Some(json!({ "error": error.kind })),
            );
            failed(error)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use draggy_voice::event::{Stage, StoppedTurn};

    fn with_voices(names: &[&str]) -> (tempfile::TempDir, VoiceManager) {
        let folder = tempfile::tempdir().expect("temp");
        let voices = folder.path().join("voice/voices");
        std::fs::create_dir_all(&voices).expect("folder");
        for name in names {
            std::fs::write(voices.join(format!("{name}.safetensors")), "x").expect("voice");
        }
        let manager = VoiceManager::new(folder.path());
        (folder, manager)
    }

    #[test]
    fn a_new_manager_has_loaded_and_fetched_nothing() {
        let folder = tempfile::tempdir().expect("temp");
        let manager = VoiceManager::new(folder.path());
        let status = manager.status();
        assert_eq!(status["active"], false);
        assert_eq!(status["supported"], native::is_supported());
        assert_eq!(status["installed"], false);
        assert_eq!(status["downloading"], false);
        assert_eq!(status["downloadedBytes"], 0);
        assert_eq!(
            status["missingFiles"].as_array().map(Vec::len),
            Some(manifest::FILES.len())
        );
        assert_eq!(status["voices"], json!([]));
        assert_eq!(status["defaultVoice"], "Miles");
        assert_eq!(status["activeVoice"], "Miles");
        assert_eq!(status["modelsDir"], json!(folder.path().join("voice")));
        assert!(
            !folder.path().join("voice").exists(),
            "asking made a folder"
        );
        manager.shutdown();
    }

    #[test]
    fn only_an_installed_voice_can_be_chosen_while_voice_is_closed() {
        let (_folder, manager) = with_voices(&["Miles", "Easton"]);
        assert_eq!(manager.set_voice("Easton"), Ok("Miles".to_owned()));
        assert_eq!(
            manager.voices(),
            json!({ "voices": ["Easton", "Miles"], "active": "Easton", "default": "Miles" })
        );
        let refused = manager.set_voice("Russell").expect_err("not installed");
        assert!(refused.message.contains("Russell"));
        assert_eq!(manager.active_voice(), "Easton");
    }

    #[test]
    fn one_download_runs_at_a_time_and_shutting_down_cancels_it() {
        let folder = tempfile::tempdir().expect("temp");
        let manager = VoiceManager::new(folder.path());
        let (cancel, loaded) = manager.begin_download().expect("the slot is free");
        assert!(manager.begin_download().is_none());
        loaded.store(42, Ordering::Relaxed);
        assert_eq!(manager.status()["downloading"], true);
        assert_eq!(manager.status()["downloadedBytes"], 42);
        manager.shutdown();
        assert!(cancel.is_cancelled());
        manager.end_download();
        assert!(manager.begin_download().is_some());
    }

    #[test]
    fn microphone_sound_is_base64_of_little_endian_floats() {
        let bytes: Vec<u8> = [0.5_f32, -1.0]
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        assert_eq!(decode_pcm(&STANDARD.encode(bytes)).unwrap(), [0.5, -1.0]);
        assert!(decode_pcm(&STANDARD.encode([1, 2, 3])).is_err());
        assert!(decode_pcm("not base64!").is_err());
    }

    #[test]
    fn requests_are_read_by_the_renderers_names_and_errors_do_not_quote_them() {
        let sound: FeedRequest = request(vec![json!({
            "pcmBase64": "", "assistantSpeaking": true, "bargeInEnabled": true, "pushToTalkActive": true
        })])
        .unwrap();
        assert!(sound.assistant_speaking && sound.barge_in_enabled);
        assert_eq!(sound.push_to_talk_active, Some(true));
        let progress: SpeakRequest = request(vec![json!({
            "turnId": "t1", "playedS": 1.5, "active": true
        })])
        .unwrap();
        assert_eq!(progress.played_s, Some(1.5));
        // The renderer sends numbers. Refusing them would leave every reply unspoken.
        let numbered: SpeakRequest = request(vec![json!({ "turnId": 7, "rate": 1 })]).unwrap();
        assert_eq!(numbered.turn_id, "7");
        assert!(request::<OpenRequest>(Vec::new()).unwrap().voice.is_none());
        let wrong = json!({ "turnId": "t1", "playedS": "my secret words" });
        let error = request::<SpeakRequest>(vec![wrong]).err().expect("refused");
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn the_log_gets_numbers_and_never_words() {
        let words = "my secret words";
        let events = [
            VoiceEvent::BargeIn(StoppedTurn {
                spoken: words.into(),
                unspoken: words.into(),
                words_heard: 3,
                ..StoppedTurn::default()
            }),
            VoiceEvent::Utterance {
                text: words.into(),
                duration_s: 1.0,
                transcribe_ms: 2,
                turn_ms: 3,
                began_ms_ago: 4,
                ended_ms_ago: 5,
                ended: true,
            },
            VoiceEvent::TtsDone {
                turn_id: "t1".into(),
                error: Some(words.into()),
                total_duration_s: 1.0,
                error_kind: Some("synthesis".into()),
            },
            VoiceEvent::EngineFailed {
                stage: Stage::SpeechToText,
                kind: "Backend".into(),
            },
        ];
        for event in &events {
            let (message, data) = log_line(event).expect("logged");
            assert!(!format!("{message}{data}").contains("secret"));
        }
    }
}
