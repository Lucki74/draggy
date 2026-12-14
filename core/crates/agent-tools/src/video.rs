//! `video_info`, `video_view` and `video_frame` from `app/src/tools/video.ts`. The frames and the index come from a
//! `VideoBackend`; `MediaVideoBackend` is the one over ffmpeg and the chat database.

mod media;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::video_handle::{self, describe_meta, format_duration};
use draggy_media::{MAX_VIEW_FRAMES, Segment, SegmentKind, VideoIndex, VideoMeta, select_frames};
use draggy_tools::fs_guard::{Guard, ResolveOptions};
use serde_json::{Value, json};

pub use media::MediaVideoBackend;

use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};
use crate::{js, patch_step};

/// How long a tool waits for an index to build before it goes on without one.
pub const VIDEO_INDEX_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Past this many segments the timeline is told in one-minute buckets.
pub const MAX_TIMELINE_LINES: usize = 200;
const DEFAULT_VIEW_FRAMES: f64 = 8.0;
/// A frame rate for a video whose metadata has none.
const FALLBACK_FPS: f64 = 30.0;

/// A video of the chat as the model knows it: `v1`, `v2`… in order of first appearance.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatVideo {
    pub id: String,
    pub hash: String,
    pub name: String,
    pub meta: Option<VideoMeta>,
}

/// A video copied into the store, as an import answers.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedVideo {
    pub hash: String,
    pub name: String,
    pub meta: VideoMeta,
}

/// One frame as base64 JPEG, at the time it was taken from.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub time_s: f64,
    pub jpeg_base64: String,
}

/// The frames of a range view: separate images, or one contact sheet read left to right.
#[derive(Debug, Clone, PartialEq)]
pub enum Frames {
    Separate(Vec<Frame>),
    Sheet { cols: u32, jpeg_base64: String },
}

/// Where the tools get indexes and pixels. Each error is the sentence the model reads.
pub trait VideoBackend {
    /// The stored index, building it first and waiting up to `VIDEO_INDEX_WAIT`. `None` while it is not ready.
    fn index(&mut self, hash: &str) -> Option<VideoIndex>;
    /// The stored index, without building one.
    fn stored_index(&mut self, hash: &str) -> Option<VideoIndex>;
    /// Copies a video file the guard already allowed into the store.
    fn import(&mut self, path: &Path) -> Result<ImportedVideo, String>;
    fn frames(&mut self, hash: &str, times: &[f64], grid: bool) -> Result<Frames, String>;
    fn frame(&mut self, hash: &str, time_s: f64) -> Result<Frame, String>;
}

/// `75.5`, `"75.5"`, `"1:15.5"` or `"0:01:15.5"` in seconds; `None` for anything else.
pub fn parse_time(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(number) => number.as_f64().filter(|seconds| seconds.is_finite()),
        Value::String(text) => {
            let text = text.trim();
            let parts: Vec<&str> = text.split(':').collect();
            if text.is_empty() || parts.len() > 3 || !parts.iter().all(|part| is_decimal(part)) {
                return None;
            }
            Some(parts.iter().fold(0.0, |total, part| {
                total * 60.0 + part.parse::<f64>().unwrap_or(0.0)
            }))
        }
        _ => None,
    }
}

/// `^\d+(\.\d+)?$`.
fn is_decimal(part: &str) -> bool {
    let (whole, fraction) = part.split_once('.').unwrap_or((part, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    digits(whole) && digits(fraction)
}

/// `01:07.5`: tenths are enough to name a frame and short enough for a long timeline.
pub fn clock(seconds: f64) -> String {
    let tenths = js::round(seconds.max(0.0) * 10.0);
    let minutes = (tenths / 600.0).floor();
    let rest = (tenths % 600.0) / 10.0;
    format!("{minutes:02}:{:0>4}", js::to_fixed(rest, 1))
}

fn describe_segment(segment: &Segment) -> String {
    match segment.kind {
        SegmentKind::Static => "static".to_owned(),
        SegmentKind::Motion => format!(
            "motion ({} {})",
            segment.changes,
            if segment.changes == 1 {
                "change"
            } else {
                "changes"
            }
        ),
    }
}

/// One line per segment, or minute buckets when that would be too long to be useful.
pub fn format_timeline(segments: &[Segment], start: f64, end: f64) -> Vec<String> {
    let in_range: Vec<&Segment> = segments
        .iter()
        .filter(|segment| segment.end_s > start && segment.start_s < end)
        .collect();
    if in_range.len() <= MAX_TIMELINE_LINES {
        return in_range
            .iter()
            .map(|segment| {
                format!(
                    "{}-{} {}",
                    clock(segment.start_s),
                    clock(segment.end_s),
                    describe_segment(segment)
                )
            })
            .collect();
    }
    let mut buckets: Vec<(f64, usize, usize)> = Vec::new();
    for segment in &in_range {
        let minute = (segment.start_s / 60.0).floor();
        let moving = usize::from(segment.kind == SegmentKind::Motion);
        match buckets.iter_mut().find(|(known, _, _)| *known == minute) {
            Some((_, count, motion)) => {
                *count += 1;
                *motion += moving;
            }
            None => buckets.push((minute, 1, moving)),
        }
    }
    let mut lines: Vec<String> = buckets
        .into_iter()
        .map(|(minute, count, motion)| {
            format!(
                "{}-{} {count} segments, {motion} with motion",
                clock(minute * 60.0),
                clock((minute + 1.0) * 60.0)
            )
        })
        .collect();
    lines.push(format!(
        "{} segments is too many to list one by one. Call video_info again with start and end to see a range in full.",
        in_range.len()
    ));
    lines
}

/// Frames evenly spread over a range, for when there is no index to choose by.
pub fn even_times(start: f64, end: f64, count: usize) -> Vec<f64> {
    let step = (end - start) / count as f64;
    (0..count)
        .map(|at| start + step * (at as f64 + 0.5))
        .collect()
}

/// `\.[a-z0-9]{2,4}$`, ignoring case: a name that looks like a file.
fn has_file_extension(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        (2..=4).contains(&extension.len())
            && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn looked_again(tool: &str) -> String {
    format!(
        "TOOL RESULT ({tool}): You already looked at exactly this in this turn and its frames are above. Do not call it again: answer the user now from what you saw."
    )
}

fn no_vision(tool: &str) -> String {
    format!("TOOL RESULT ({tool}): This model cannot see video frames. Say so instead of guessing.")
}

fn handle_meta(meta: &VideoMeta) -> video_handle::VideoMeta {
    video_handle::VideoMeta {
        duration_s: meta.duration_s,
        width: meta.width,
        height: meta.height,
        fps: meta.fps,
    }
}

pub struct VideoGroup {
    specs: Vec<ToolSpec>,
    backend: Box<dyn VideoBackend>,
    videos: Vec<ChatVideo>,
    vision: bool,
    /// The project folder, where a video named by path may be imported from.
    project: Option<(PathBuf, Guard)>,
    /// What was looked at in this turn, so a second identical ask gets words, not pictures again.
    looked: HashSet<String>,
}

impl VideoGroup {
    /// One group per turn: `videos` are the chat's, `vision` says the model can read pictures.
    pub fn new(backend: Box<dyn VideoBackend>, videos: Vec<ChatVideo>, vision: bool) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/video.json")),
            backend,
            videos,
            vision,
            project: None,
            looked: HashSet::new(),
        }
    }

    /// Lets a call name a video file inside `root`, checked by `guard` as file reads are.
    pub fn with_project(mut self, root: PathBuf, guard: Guard) -> Self {
        self.project = Some((root, guard));
        self
    }

    /// `v1`, the file name, or a path in the project folder, which is imported first.
    fn resolve(&mut self, raw: Option<&Value>) -> Result<ChatVideo, String> {
        let wanted = js::string_or_empty(raw);
        let wanted = wanted.trim();
        if wanted.is_empty() && self.videos.len() == 1 {
            return Ok(self.videos[0].clone());
        }
        let lower = wanted.to_lowercase();
        if let Some(known) = self
            .videos
            .iter()
            .find(|video| video.id == lower || video.name == wanted)
        {
            return Ok(known.clone());
        }
        if let Some((root, guard)) = &self.project
            && has_file_extension(wanted)
        {
            let options = ResolveOptions {
                must_exist: true,
                create_parents: false,
                op: "video",
            };
            if let Ok(path) = guard.resolve_within(std::slice::from_ref(root), wanted, options) {
                let imported = self.backend.import(&path)?;
                let video = ChatVideo {
                    id: format!("v{}", self.videos.len() + 1),
                    hash: imported.hash,
                    name: imported.name,
                    meta: Some(imported.meta),
                };
                self.videos.push(video.clone());
                return Ok(video);
            }
        }
        let ids: Vec<&str> = self.videos.iter().map(|video| video.id.as_str()).collect();
        Err(format!(
            "There is no video {} in this chat. Known videos: {}.",
            if wanted.is_empty() {
                "(none given)"
            } else {
                wanted
            },
            if ids.is_empty() {
                "none".to_owned()
            } else {
                ids.join(", ")
            }
        ))
    }

    /// True the second time the same key is asked for in this turn.
    fn looked_before(&mut self, key: String) -> bool {
        !self.looked.insert(key)
    }

    fn push_step(ctx: &mut ToolContext<'_>, content: String) -> String {
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "video".to_owned(),
            content: Some(content),
            is_complete: Some(false),
            ..SearchStep::default()
        });
        ctx.show_steps();
        id
    }

    fn info(&mut self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let video = match self.resolve(args.get("video")) {
            Ok(video) => video,
            Err(message) => return format!("TOOL RESULT (video_info): {message}"),
        };
        let step_id = Self::push_step(
            ctx,
            text.text("videoStepInfo")
                .replacen("{name}", &video.name, 1),
        );
        let index = self.backend.index(&video.hash);
        patch_step(ctx.steps, &step_id, |step| {
            step.is_complete = Some(true);
            step.extra.insert(
                "videoSeen".to_owned(),
                json!(format!(
                    "Read the timeline of {} \"{}\".",
                    video.id, video.name
                )),
            );
        });
        let mut head = format!("{} \"{}\"", video.id, video.name);
        if let Some(meta) = &video.meta {
            head.push_str(&format!(
                "\n{} ({}s), {}, {} audio",
                format_duration(meta.duration_s),
                js::to_fixed(meta.duration_s, 1),
                describe_meta(&handle_meta(meta)),
                if meta.has_audio { "with" } else { "no" }
            ));
        }
        let Some(index) = index else {
            return format!(
                "TOOL RESULT (video_info): {head}\nThe index is still building. video_view still works with evenly spaced frames; try video_info again shortly."
            );
        };
        let duration = index.meta.duration_s;
        let start = parse_time(args.get("start")).unwrap_or(0.0).max(0.0);
        let end = parse_time(args.get("end"))
            .unwrap_or(duration)
            .min(duration);
        if end <= start {
            return "TOOL RESULT (video_info): end must come after start.".to_owned();
        }
        let lines = format_timeline(&index.segments, start, end);
        format!(
            "TOOL RESULT (video_info): {head}\n{} distinct segments. Timeline {}-{}:\n{}",
            index.segments.len(),
            clock(start),
            clock(end),
            lines.join("\n")
        )
    }

    fn view(&mut self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        if !self.vision {
            return no_vision("video_view");
        }
        let video = match self.resolve(args.get("video")) {
            Ok(video) => video,
            Err(message) => return format!("TOOL RESULT (video_view): {message}"),
        };
        let duration = video.meta.as_ref().map_or(0.0, |meta| meta.duration_s);
        let start = parse_time(args.get("start"))
            .unwrap_or(0.0)
            .max(0.0)
            .min(duration);
        let end = parse_time(args.get("end"))
            .unwrap_or(duration)
            .min(duration);
        if end <= start {
            return "TOOL RESULT (video_view): end must come after start.".to_owned();
        }
        let asked = js::number(args.get("max_frames"));
        let asked = if asked.is_nan() || asked == 0.0 {
            DEFAULT_VIEW_FRAMES
        } else {
            asked
        };
        let max = js::round(asked).clamp(1.0, MAX_VIEW_FRAMES as f64) as usize;
        let grid = matches!(args.get("grid"), Some(Value::Bool(true)))
            || args.get("grid").and_then(Value::as_str) == Some("true");
        let key = format!(
            "view:{}:{}-{}:{max}:{grid}",
            video.hash,
            js::to_fixed(start, 2),
            js::to_fixed(end, 2)
        );
        if self.looked_before(key) {
            return looked_again("video_view");
        }

        let range = format!("{}-{}", clock(start), clock(end));
        let step_id = Self::push_step(
            ctx,
            text.text("videoStepView")
                .replacen("{name}", &video.name, 1)
                .replacen("{range}", &range, 1),
        );
        let index = self.backend.index(&video.hash);
        let (shown, skipped): (Vec<Option<Segment>>, usize) = match &index {
            Some(index) => {
                let selection = select_frames(&index.segments, start, end, max);
                (
                    selection.shown.into_iter().map(Some).collect(),
                    selection.skipped,
                )
            }
            None => (vec![None; max], 0),
        };
        let times: Vec<f64> = match &index {
            Some(_) => shown
                .iter()
                .flatten()
                .map(|segment| segment.rep_s)
                .collect(),
            None => even_times(start, end, max),
        };
        let reply = self.backend.frames(&video.hash, &times, grid);
        patch_step(ctx.steps, &step_id, |step| {
            step.is_complete = Some(true);
            if reply.is_ok() {
                step.extra.insert(
                    "videoSeen".to_owned(),
                    json!(format!(
                        "Looked at {} \"{}\" {range} ({} frames).",
                        video.id,
                        video.name,
                        times.len()
                    )),
                );
                step.extra.insert(
                    "videoFrames".to_owned(),
                    json!({ "hash": video.hash, "times": times }),
                );
            }
        });
        let frames = match reply {
            Ok(frames) => frames,
            Err(error) => return format!("TOOL RESULT (video_view): {error}"),
        };

        let mut lines: Vec<String> = Vec::new();
        let mut refused = 0;
        match frames {
            Frames::Sheet { cols, jpeg_base64 } if grid => {
                if !ctx.attach_image(jpeg_base64) {
                    refused = times.len();
                }
                lines.push(format!(
                    "One contact sheet, {cols} tiles per row, read left to right then top to bottom:"
                ));
            }
            Frames::Sheet { .. } => {}
            Frames::Separate(frames) => {
                for frame in frames {
                    if !ctx.attach_image(frame.jpeg_base64) {
                        refused += 1;
                    }
                }
            }
        }
        for (at, time) in times.iter().enumerate() {
            let covers =
                shown
                    .get(at)
                    .and_then(Option::as_ref)
                    .map_or_else(String::new, |segment| {
                        format!(
                            ", covers {}-{}s, {}",
                            js::to_fixed(segment.start_s, 1),
                            js::to_fixed(segment.end_s, 1),
                            if segment.kind == SegmentKind::Static {
                                "unchanged".to_owned()
                            } else {
                                describe_segment(segment)
                            }
                        )
                    });
            lines.push(format!(
                "{} {}: t={}s{covers}",
                if grid { "tile" } else { "image" },
                at + 1,
                js::to_fixed(*time, 1)
            ));
        }
        if index.is_none() {
            lines.push("The index is still building, so these frames are evenly spaced rather than one per distinct stretch.".to_owned());
        }
        if skipped > 0 {
            lines.push(format!(
                "{skipped} more distinct segments in this range were not shown. Call again with a narrower range to see them."
            ));
        }
        if refused > 0 {
            lines.push(format!(
                "{refused} frames were not sent: this turn's image budget is used up. Answer from what you have seen."
            ));
        }
        format!(
            "TOOL RESULT (video_view): {} {range}. The frames follow this message.\n{}",
            video.id,
            lines.join("\n")
        )
    }

    fn frame(&mut self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        if !self.vision {
            return no_vision("video_frame");
        }
        let has_time = !js::is_blank(args.get("time"));
        let has_frame = !js::is_blank(args.get("frame"));
        if has_time == has_frame {
            return "TOOL RESULT (video_frame): give either time or frame, not both and not neither."
                .to_owned();
        }
        let video = match self.resolve(args.get("video")) {
            Ok(video) => video,
            Err(message) => return format!("TOOL RESULT (video_frame): {message}"),
        };
        let fps = video
            .meta
            .as_ref()
            .map(|meta| meta.fps)
            .filter(|fps| *fps != 0.0 && !fps.is_nan())
            .unwrap_or(FALLBACK_FPS);
        let asked = if has_time {
            parse_time(args.get("time"))
        } else {
            Some((js::number(args.get("frame")) + 0.5) / fps)
        };
        let Some(asked) = asked.filter(|seconds| seconds.is_finite() && *seconds >= 0.0) else {
            return "TOOL RESULT (video_frame): the time or frame could not be read.".to_owned();
        };
        if self.looked_before(format!("frame:{}@{}", video.hash, js::to_fixed(asked, 3))) {
            return looked_again("video_frame");
        }

        let step_id = Self::push_step(
            ctx,
            text.text("videoStepFrame")
                .replacen("{name}", &video.name, 1)
                .replacen("{time}", &clock(asked), 1),
        );
        let reply = self.backend.frame(&video.hash, asked);
        patch_step(ctx.steps, &step_id, |step| {
            step.is_complete = Some(true);
            if let Ok(frame) = &reply {
                step.extra.insert(
                    "videoSeen".to_owned(),
                    json!(format!(
                        "Looked at the frame of {} \"{}\" at {}.",
                        video.id,
                        video.name,
                        clock(frame.time_s)
                    )),
                );
                step.extra.insert(
                    "videoFrames".to_owned(),
                    json!({ "hash": video.hash, "times": [frame.time_s] }),
                );
            }
        });
        let frame = match reply {
            Ok(frame) => frame,
            Err(error) => return format!("TOOL RESULT (video_frame): {error}"),
        };
        let time_s = frame.time_s;
        let sent = ctx.attach_image(frame.jpeg_base64);
        let place = self
            .backend
            .stored_index(&video.hash)
            .and_then(|index| {
                index
                    .segments
                    .into_iter()
                    .find(|segment| time_s >= segment.start_s && time_s < segment.end_s)
            })
            .map_or_else(String::new, |segment| {
                format!(
                    " It belongs to the {} segment {}-{}.",
                    describe_segment(&segment),
                    clock(segment.start_s),
                    clock(segment.end_s)
                )
            });
        if !sent {
            return format!(
                "TOOL RESULT (video_frame): the frame at t={}s was not sent: this turn's image budget is used up.",
                js::to_fixed(time_s, 2)
            );
        }
        format!(
            "TOOL RESULT (video_frame): {} at t={}s (frame {}).{place} The image follows this message.",
            video.id,
            js::to_fixed(time_s, 2),
            (time_s * fps).floor()
        )
    }
}

impl ToolGroup for VideoGroup {
    fn group(&self) -> &'static str {
        "video"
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
        match name {
            "video_info" => self.info(args, ctx, text),
            "video_view" => self.view(args, ctx, text),
            _ => self.frame(args, ctx, text),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn times_read_seconds_and_clock_forms() {
        assert_eq!(parse_time(Some(&json!(75.5))), Some(75.5));
        assert_eq!(parse_time(Some(&json!("75.5"))), Some(75.5));
        assert_eq!(parse_time(Some(&json!("1:15.5"))), Some(75.5));
        assert_eq!(parse_time(Some(&json!("0:01:15.5"))), Some(75.5));
        for unreadable in [
            json!(""),
            json!("1:2:3:4"),
            json!("1.2.3"),
            json!("-4"),
            json!(".5"),
            json!(true),
        ] {
            assert_eq!(parse_time(Some(&unreadable)), None, "{unreadable}");
        }
        assert_eq!(parse_time(None), None);
    }

    #[test]
    fn clock_keeps_tenths() {
        assert_eq!(clock(67.5), "01:07.5");
        assert_eq!(clock(0.0), "00:00.0");
        assert_eq!(clock(-3.0), "00:00.0");
        assert_eq!(clock(599.96), "10:00.0");
    }

    #[test]
    fn even_times_sit_in_the_middle_of_each_slice() {
        assert_eq!(even_times(0.0, 8.0, 4), [1.0, 3.0, 5.0, 7.0]);
    }

    #[test]
    fn a_long_timeline_is_told_in_minutes() {
        let segments: Vec<Segment> = (0..250)
            .map(|at| Segment {
                start_s: f64::from(at),
                end_s: f64::from(at + 1),
                rep_s: f64::from(at) + 0.5,
                change_score: 0.0,
                kind: if at % 2 == 0 {
                    SegmentKind::Motion
                } else {
                    SegmentKind::Static
                },
                changes: 1,
            })
            .collect();
        let lines = format_timeline(&segments, 0.0, 250.0);
        assert_eq!(lines[0], "00:00.0-01:00.0 60 segments, 30 with motion");
        assert_eq!(lines[4], "04:00.0-05:00.0 10 segments, 5 with motion");
        assert_eq!(
            lines[5],
            "250 segments is too many to list one by one. Call video_info again with start and end to see a range in full."
        );
        assert_eq!(
            format_timeline(&segments[..2], 0.0, 1.5),
            [
                "00:00.0-00:01.0 motion (1 change)",
                "00:01.0-00:02.0 static"
            ]
        );
    }
}
