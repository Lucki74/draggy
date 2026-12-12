//! The production `VideoBackend`: frames through `draggy_media` (ffmpeg as hidden children) and indexes kept in the
//! chat database, as `app/src-tauri/src/ipc/video.rs` serves them to the app.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_media::{
    CancelToken, FRAME_MAX_SIDE, FfmpegPaths, INDEX_VERSION, IndexOptions, MAX_VIDEO_BYTES,
    MAX_VIEW_FRAMES, MediaError, VIEW_MAX_SIDE, VideoIndex, VideoMeta,
};
use draggy_storage::Storage;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use super::{Frame, Frames, ImportedVideo, VIDEO_INDEX_WAIT, VideoBackend};
use crate::web::block_on;

const MISSING: &str = "The video file is no longer stored.";

pub struct MediaVideoBackend {
    storage: Arc<Storage>,
    paths: FfmpegPaths,
    runtime: Handle,
    /// Index builds still running. One outlives a tool's wait and is picked up by the next call.
    building: HashMap<String, JoinHandle<Result<(), MediaError>>>,
}

impl MediaVideoBackend {
    pub fn new(storage: Arc<Storage>, paths: FfmpegPaths, runtime: Handle) -> Self {
        Self {
            storage,
            paths,
            runtime,
            building: HashMap::new(),
        }
    }

    fn file(&self, hash: &str) -> Result<PathBuf, String> {
        match self.storage.video_path(hash) {
            Ok(Some(path)) => Ok(path),
            Ok(None) => Err(MISSING.to_owned()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Metadata from a stored index, else from ffprobe.
    fn meta(&mut self, hash: &str, file: &Path) -> Result<VideoMeta, String> {
        if let Some(index) = self.stored_index(hash) {
            return Ok(index.meta);
        }
        block_on(&self.runtime, draggy_media::probe(&self.paths, file))
            .map_err(|error| error.to_string())
    }
}

/// Keeps a seek a little short of the end, where ffmpeg would find no frame.
fn clamp_time(time_s: f64, duration_s: f64) -> f64 {
    time_s.clamp(0.0, (duration_s - 0.05).max(0.0))
}

async fn build_index(
    storage: Arc<Storage>,
    paths: FfmpegPaths,
    hash: String,
) -> Result<(), MediaError> {
    let file = storage
        .video_path(&hash)
        .ok()
        .flatten()
        .ok_or(MediaError::NoVideoStream)?;
    let meta = draggy_media::probe(&paths, &file).await?;
    let options = IndexOptions::for_meta(&meta);
    let built =
        draggy_media::index(&paths, &file, &meta, options, |_| {}, &CancelToken::new()).await?;
    let json =
        serde_json::to_string(&built).map_err(|error| MediaError::Probe(error.to_string()))?;
    storage
        .put_video_index(&hash, i64::from(INDEX_VERSION), &json)
        .map_err(|error| MediaError::Io(std::io::Error::other(error.to_string())))
}

impl VideoBackend for MediaVideoBackend {
    fn index(&mut self, hash: &str) -> Option<VideoIndex> {
        if let Some(index) = self.stored_index(hash) {
            return Some(index);
        }
        let job = self.building.entry(hash.to_owned()).or_insert_with(|| {
            let (storage, paths) = (Arc::clone(&self.storage), self.paths.clone());
            self.runtime
                .spawn(build_index(storage, paths, hash.to_owned()))
        });
        let finished = block_on(&self.runtime, tokio::time::timeout(VIDEO_INDEX_WAIT, job));
        let Ok(outcome) = finished else {
            return None;
        };
        self.building.remove(hash);
        if let Ok(Err(error)) = outcome {
            tracing::warn!(target: "agent-tools", code = error.code(), "video index failed");
        }
        self.stored_index(hash)
    }

    fn stored_index(&mut self, hash: &str) -> Option<VideoIndex> {
        let row = self.storage.get_video_index(hash).ok()??;
        (row.version == i64::from(INDEX_VERSION))
            .then(|| serde_json::from_str(&row.json).ok())
            .flatten()
    }

    fn import(&mut self, path: &Path) -> Result<ImportedVideo, String> {
        // Probing first refuses audio files and long videos before anything is copied.
        let meta = block_on(&self.runtime, draggy_media::probe(&self.paths, path))
            .map_err(|error| error.to_string())?;
        let size = std::fs::metadata(path).map_or(0, |found| found.len());
        if size > MAX_VIDEO_BYTES {
            return Err("The video is larger than 4GB.".to_owned());
        }
        let (hash, _) = self
            .storage
            .import_video(path)
            .map_err(|error| error.to_string())?;
        let name = path.file_name().map_or_else(
            || "video".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        Ok(ImportedVideo { hash, name, meta })
    }

    fn frames(&mut self, hash: &str, times: &[f64], grid: bool) -> Result<Frames, String> {
        let file = self.file(hash)?;
        let meta = self.meta(hash, &file)?;
        let times: Vec<f64> = times
            .iter()
            .filter(|time| time.is_finite())
            .take(MAX_VIEW_FRAMES)
            .map(|time| clamp_time(*time, meta.duration_s))
            .collect();
        if times.is_empty() {
            return Err("At least one time is required.".to_owned());
        }
        if grid {
            let cols = (times.len() as f64).sqrt().ceil() as u32;
            let sheet =
                draggy_media::contact_sheet(&self.paths, &file, &meta, &times, VIEW_MAX_SIDE, cols);
            let bytes = block_on(&self.runtime, sheet).map_err(|error| error.to_string())?;
            return Ok(Frames::Sheet {
                cols,
                jpeg_base64: STANDARD.encode(bytes),
            });
        }
        let mut frames = Vec::with_capacity(times.len());
        for time_s in times {
            let bytes = block_on(
                &self.runtime,
                draggy_media::extract_frame(&self.paths, &file, time_s, VIEW_MAX_SIDE),
            )
            .map_err(|error| error.to_string())?;
            frames.push(Frame {
                time_s,
                jpeg_base64: STANDARD.encode(bytes),
            });
        }
        Ok(Frames::Separate(frames))
    }

    fn frame(&mut self, hash: &str, time_s: f64) -> Result<Frame, String> {
        let file = self.file(hash)?;
        let meta = self.meta(hash, &file)?;
        let time_s = clamp_time(time_s, meta.duration_s);
        let bytes = block_on(
            &self.runtime,
            draggy_media::extract_frame(&self.paths, &file, time_s, FRAME_MAX_SIDE),
        )
        .map_err(|error| error.to_string())?;
        Ok(Frame {
            time_s,
            jpeg_base64: STANDARD.encode(bytes),
        })
    }
}
