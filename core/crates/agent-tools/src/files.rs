//! `read_file`, `write_file` and `edit_file` from `app/src/tools/files.ts` for a headless host: over
//! `draggy_tools::files::FileOps` on disk, or through an editor that holds the files, unsaved changes included.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::project_memory::{find_memory, render_folder_rules};
use draggy_agent::resume::SearchStep;
use draggy_tools::files::{ContentKind, FileOps, apply_edit};
use draggy_tools::fs_guard::{Guard, MAX_READ_BYTES, lines_from};
use serde_json::{Value, json};

use crate::diagnostics::{self, Diagnostics};
use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::workspace::{NoCheckpoints, NoRecycler, WorkspaceContext, strip_verbatim};
use crate::{js, patch_step};

/// The workspace id the file tools file everything under. A headless host has one folder, so one id.
const WORKSPACE: &str = "cli";

/// Text files as an editor holds them, unsaved changes included. Paths are absolute and already checked. Shared by
/// read-only calls that run at once.
pub trait EditorFiles: Send + Sync {
    fn can_read(&self) -> bool;
    fn can_write(&self) -> bool;
    fn read(&self, path: &Path) -> Result<String, String>;
    fn write(&self, path: &Path, text: &str) -> Result<(), String>;
}

/// The app's own file channels, which take the path as the model wrote it and answer as `fs:read`, `fs:write` and
/// `fs:edit` answer the window: `{success, path, ...}` or `{success: false, error}`.
pub trait FileChannels: Send + Sync {
    /// The workspace these channels write to, which the window needs to read a file from the same place.
    fn workspace(&self) -> &str;
    fn read(&self, target: &str) -> Value;
    /// `fs:readLines`: `{success, path, text, first, last, more}`.
    fn read_lines(&self, target: &str, start: u64, count: Option<u64>) -> Value;
    fn write(&self, target: &str, contents: &str) -> Value;
    /// `expected` is the count as the window sends it, `Number(expected) || 1`; the channel reads it as `fs:edit` does.
    fn edit(&self, target: &str, find: &str, replace: &str, expected: f64) -> Value;
}

/// The folders a workspace id may reach: always the one project folder.
type Roots = Box<dyn Fn(&str) -> Vec<PathBuf> + Send + Sync>;

pub struct FilesGroup {
    specs: Vec<ToolSpec>,
    workspace: WorkspaceContext,
    files: FileOps<NoCheckpoints, NoRecycler, Roots>,
    /// The editor's files, when it offers them; the tools then read and write through it.
    editor: Option<Box<dyn EditorFiles>>,
    /// The app's file channels, which the tools then go through as the web loop does.
    channels: Option<Box<dyn FileChannels>>,
    /// Folders whose rules were given, lowercased. A registry is built per turn, so this is once per turn.
    ruled: Mutex<HashSet<String>>,
    /// Whether a folder's rules come with the files in it; a chat's own folder has none.
    rules: bool,
    /// Language servers, which check each file the tools change and answer `lsp_diagnostics`.
    diagnostics: Option<Arc<dyn Diagnostics>>,
}

impl FilesGroup {
    pub fn new(workspace: WorkspaceContext) -> Self {
        let folder = workspace.root.clone();
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/files.json")),
            files: FileOps::new(
                Guard::new([]),
                NoCheckpoints,
                NoRecycler,
                Box::new(move |_: &str| vec![folder.clone()]),
            ),
            workspace,
            editor: None,
            channels: None,
            ruled: Mutex::default(),
            rules: true,
            diagnostics: None,
        }
    }

    /// Checks changed files with the language servers and offers `lsp_diagnostics`.
    pub fn with_diagnostics(mut self, diagnostics: Arc<dyn Diagnostics>) -> Self {
        self.specs.extend(parse_specs(include_str!(
            "../../../../shared/tools/lsp.json"
        )));
        self.diagnostics = Some(diagnostics);
        self
    }

    /// `lspCheck` in `files.ts`: what the servers say about a file the tools just changed.
    fn checked(&self, path: &Path) -> String {
        match &self.diagnostics {
            Some(diagnostics) => diagnostics::edit_suffix(
                &diagnostics.check(&[path.to_path_buf()], draggy_lsp::EDIT_TIMEOUT),
            ),
            None => String::new(),
        }
    }

    fn lsp_diagnostics(&self, args: &Value) -> Result<String, String> {
        let Some(diagnostics) = &self.diagnostics else {
            return Err(
                "TOOL RESULT (lsp_diagnostics): Language servers are not available here."
                    .to_owned(),
            );
        };
        let path = self
            .workspace
            .resolve(&js::string(args.get("path")), true, "read")
            .map_err(|error| format!("TOOL RESULT (lsp_diagnostics): {error}"))?;
        let found = diagnostics.check(std::slice::from_ref(&path), draggy_lsp::TOOL_TIMEOUT);
        Ok(diagnostics::tool_text(&path, &found))
    }

    pub fn with_editor(mut self, editor: Option<Box<dyn EditorFiles>>) -> Self {
        self.editor = editor;
        self
    }

    pub fn with_channels(mut self, channels: Box<dyn FileChannels>) -> Self {
        self.channels = Some(channels);
        self
    }

    /// `folderRules` gives none without a project root.
    pub fn without_folder_rules(mut self) -> Self {
        self.rules = false;
        self
    }

    /// `folderRules` in `files.ts`: the closest `AGENTS.md` or `DRAGGY.md` below the root, the first time a file in its
    /// folder is touched. The root file is already in the prompt, so it is never given here.
    fn folder_rules(&self, path: &Path) -> String {
        if !self.rules {
            return String::new();
        }
        let path = strip_verbatim(path.to_path_buf());
        let folder = path
            .parent()
            .map(|folder| folder.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !self
            .ruled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(folder)
        {
            return String::new();
        }
        // Resolved paths are canonical, so the root is too before the two are compared.
        let root = std::fs::canonicalize(&self.workspace.root)
            .map_or_else(|_| self.workspace.root.clone(), strip_verbatim);
        let mut read = |relative: &str| std::fs::read_to_string(root.join(relative)).ok();
        find_memory(
            &mut read,
            &root.to_string_lossy(),
            Some(&path.to_string_lossy()),
        )
        .filter(|memory| memory.path.contains('/'))
        .map(|memory| render_folder_rules(&memory))
        .unwrap_or_default()
    }

    /// The editor, when it can do everything `needs` asks of it.
    fn editor(&self, needs: impl Fn(&dyn EditorFiles) -> bool) -> Option<&dyn EditorFiles> {
        self.editor.as_deref().filter(|editor| needs(*editor))
    }

    fn read_file(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        lookup: &dyn TextLookup,
    ) -> Result<String, String> {
        let target = js::string(args.get("path"));
        let name = name_of(&target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "reading".to_owned(),
            content: Some(format!("{} **{name}**", lookup.text("readingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            ..SearchStep::default()
        });
        ctx.show_steps();
        match self.read_part(&target, args) {
            Ok((path, contents, part)) => {
                let (lines, shown) = match part {
                    Some(Part { first, last, more }) => (
                        last + 1 - first,
                        format!(
                            ", lines {first} to {last}{}",
                            if more { ", more follow" } else { "" }
                        ),
                    ),
                    None => (contents.split('\n').count() as u64, String::new()),
                };
                patch_step(ctx.steps, &id, |step| {
                    step.is_complete = Some(true);
                    step.filepath = Some(path.display().to_string());
                    step.content = Some(format!("{} **{name}**", lookup.text("readFile")));
                    step.extra.insert("lines".to_owned(), json!(lines));
                });
                ctx.show_steps();
                Ok(format!(
                    "TOOL RESULT (read_file) {}{shown}:\n{contents}{}",
                    path.display(),
                    self.folder_rules(&path)
                ))
            }
            Err(error) => {
                failed_step(ctx.steps, &id, &error, None);
                ctx.show_steps();
                Err(format!("TOOL RESULT (read_file): {error}"))
            }
        }
    }

    /// The whole file, or the lines `start` and `count` ask for.
    fn read_part(
        &self,
        target: &str,
        args: &Value,
    ) -> Result<(PathBuf, String, Option<Part>), String> {
        let (start, count) = (line_count(args.get("start")), line_count(args.get("count")));
        if start.is_none() && count.is_none() {
            let (path, text) = self.read_text(target)?;
            return Ok((path, text, None));
        }
        let start = start.unwrap_or(1);
        if let Some(channels) = &self.channels {
            let read = answered(channels.read_lines(target, start, count))?;
            let part = Part {
                first: read["first"].as_u64().unwrap_or(start),
                last: read["last"].as_u64().unwrap_or(start),
                more: read["more"] == true,
            };
            return Ok((path_of(&read), string_of(&read, "text"), Some(part)));
        }
        let (path, lines) = if let Some(editor) = self.editor(|editor| editor.can_read()) {
            let path = self.workspace.resolve(target, true, "read")?;
            let text = editor.read(&path)?;
            let lines = lines_from(text.as_bytes(), start, count, MAX_READ_BYTES, "read")
                .map_err(|error| error.to_string())?;
            (path, lines)
        } else {
            self.files
                .read_lines(WORKSPACE, target, start, count)
                .map_err(|error| error.to_string())?
        };
        let part = Part {
            first: lines.first,
            last: lines.last,
            more: lines.more,
        };
        Ok((path, lines.text, Some(part)))
    }

    fn read_text(&self, target: &str) -> Result<(PathBuf, String), String> {
        if let Some(channels) = &self.channels {
            let read = answered(channels.read(target))?;
            return Ok((path_of(&read), string_of(&read, "text")));
        }
        if let Some(editor) = self.editor(|editor| editor.can_read()) {
            let path = self.workspace.resolve(target, true, "read")?;
            return Ok((path.clone(), editor_text(editor, &path)?));
        }
        let opened = self
            .files
            .read(WORKSPACE, target)
            .map_err(|error| error.to_string())?;
        if opened.kind != ContentKind::Text {
            return Err(format!("{} is not a text file.", opened.path.display()));
        }
        Ok((opened.path, opened.text))
    }

    fn write_file(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        lookup: &dyn TextLookup,
    ) -> Result<String, String> {
        let target = js::string(args.get("path"));
        let contents = js::string_or_empty(args.get("content"));
        let name = name_of(&target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "edit_file".to_owned(),
            content: Some(format!("{} **{name}**...", lookup.text("savingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            file_content: Some(contents.clone()),
            ..SearchStep::default()
        });
        ctx.show_steps();
        match self.write_text(&target, &contents) {
            Ok(saved) => {
                let said = if saved.created {
                    "createdFile"
                } else {
                    "wroteFile"
                };
                patch_step(ctx.steps, &id, |step| {
                    step.is_complete = Some(true);
                    step.content = Some(format!("{} **{name}**", lookup.text(said)));
                    step.filepath = Some(saved.path.display().to_string());
                    if let Some(checkpoint) = saved.checkpoint {
                        step.extra
                            .insert("checkpointId".to_owned(), json!(checkpoint));
                    }
                    if saved.created {
                        step.extra.insert("change".to_owned(), json!("created"));
                    }
                });
                ctx.show_steps();
                Ok(format!(
                    "TOOL RESULT (write_file): {} {}.{}{}",
                    if saved.created { "Created" } else { "Replaced" },
                    saved.path.display(),
                    self.folder_rules(&saved.path),
                    self.checked(&saved.path)
                ))
            }
            Err(error) => {
                failed_step(ctx.steps, &id, &error, None);
                ctx.show_steps();
                Err(format!("TOOL RESULT (write_file): {error}"))
            }
        }
    }

    fn write_text(&self, target: &str, contents: &str) -> Result<Saved, String> {
        if let Some(channels) = &self.channels {
            let written = answered(channels.write(target, contents))?;
            return Ok(Saved {
                path: path_of(&written),
                created: written["created"] == true,
                checkpoint: written["checkpointId"].as_i64(),
            });
        }
        if let Some(editor) = self.editor(|editor| editor.can_write()) {
            let path = self.workspace.resolve(target, false, "write")?;
            let created = !path.exists();
            editor.write(&path, contents)?;
            return Ok(Saved {
                path,
                created,
                checkpoint: None,
            });
        }
        let written = self
            .files
            // Named as a chat, since this is a model's write.
            .write(WORKSPACE, target, contents, Some(WORKSPACE))
            .map_err(|error| error.to_string())?;
        Ok(Saved {
            path: written.path,
            created: written.created,
            checkpoint: None,
        })
    }

    fn edit_file(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        lookup: &dyn TextLookup,
    ) -> Result<String, String> {
        let target = js::string(args.get("path"));
        let name = name_of(&target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "edit_file".to_owned(),
            content: Some(format!("{} **{name}**...", lookup.text("savingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            ..SearchStep::default()
        });
        ctx.show_steps();
        match self.edit_text(&target, args) {
            Ok(changed) => {
                patch_step(ctx.steps, &id, |step| {
                    step.is_complete = Some(true);
                    step.content = Some(format!("{} **{name}**", lookup.text("wroteFile")));
                    step.filepath = Some(changed.path.display().to_string());
                    if let Some(checkpoint) = changed.checkpoint {
                        step.extra
                            .insert("checkpointId".to_owned(), json!(checkpoint));
                    }
                    step.extra
                        .insert("before".to_owned(), json!(changed.before));
                    step.extra.insert("after".to_owned(), json!(changed.after));
                });
                ctx.show_steps();
                Ok(format!(
                    "TOOL RESULT (edit_file): Replaced {} occurrence(s) in {}.{}{}",
                    changed.replaced,
                    changed.path.display(),
                    self.folder_rules(&changed.path),
                    self.checked(&changed.path)
                ))
            }
            Err(error) => {
                let content = format!("{} **{name}**", lookup.text("savingFile"));
                failed_step(ctx.steps, &id, &error, Some(content));
                ctx.show_steps();
                Err(format!("TOOL RESULT (edit_file): {error}"))
            }
        }
    }

    fn edit_text(&self, target: &str, args: &Value) -> Result<Changed, String> {
        let find = &js::string(args.get("find"));
        let replace = &js::string_or_empty(args.get("replace"));
        let expected = expected_count(args);
        if let Some(channels) = &self.channels {
            let edited = answered(channels.edit(target, find, replace, expected))?;
            return Ok(Changed {
                path: path_of(&edited),
                checkpoint: edited["checkpointId"].as_i64(),
                replaced: edited["replaced"].as_u64().unwrap_or_default() as usize,
                before: string_of(&edited, "before"),
                after: string_of(&edited, "after"),
            });
        }
        if let Some(editor) = self.editor(|editor| editor.can_read() && editor.can_write()) {
            let path = self.workspace.resolve(target, true, "edit")?;
            let before = editor_text(editor, &path)?;
            let applied = apply_edit(&before, find, replace, expected as i64)
                .map_err(|error| error.to_string())?;
            editor.write(&path, &applied.next)?;
            return Ok(Changed {
                path,
                checkpoint: None,
                replaced: applied.replaced,
                before,
                after: applied.next,
            });
        }
        let edited = self
            .files
            .edit(WORKSPACE, target, find, replace, expected as i64, None)
            .map_err(|error| error.to_string())?;
        Ok(Changed {
            path: edited.path,
            checkpoint: None,
            replaced: edited.replaced,
            before: edited.before,
            after: edited.after,
        })
    }
}

/// Where a write landed, and the checkpoint that undoes it when the app keeps one.
struct Saved {
    path: PathBuf,
    created: bool,
    checkpoint: Option<i64>,
}

/// An edit that landed, with the text on either side for its diff.
struct Changed {
    path: PathBuf,
    checkpoint: Option<i64>,
    replaced: usize,
    before: String,
    after: String,
}

/// What `files.ts` says when the channel gave no reason.
const NO_BRIDGE: &str = "The file tools are not available in this build.";

/// A channel's answer, or its error as `files.ts` reads it.
fn answered(answer: Value) -> Result<Value, String> {
    if answer["success"] == true {
        return Ok(answer);
    }
    Err(answer["error"]
        .as_str()
        .filter(|error| !error.is_empty())
        .unwrap_or(NO_BRIDGE)
        .to_owned())
}

fn path_of(answer: &Value) -> PathBuf {
    PathBuf::from(string_of(answer, "path"))
}

fn string_of(answer: &Value, key: &str) -> String {
    answer[key].as_str().unwrap_or_default().to_owned()
}

/// What the chat shows for a file: its name, not the whole path, as `nameOf` in `files.ts`.
fn name_of(target: &str) -> &str {
    target
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or(target)
}

/// A file step whose call failed, with the reason under it as `files.ts` shows it.
fn failed_step(steps: &mut [SearchStep], id: &str, reason: &str, content: Option<String>) {
    patch_step(steps, id, |step| {
        step.kind = "error".to_owned();
        step.is_complete = Some(true);
        // With no answer to give a reason, `files.ts` leaves it unset.
        if reason != NO_BRIDGE {
            step.extra.insert("reason".to_owned(), json!(reason));
        }
        if let Some(content) = content {
            step.content = Some(content);
        }
    });
}

/// Which lines of a file a read gave.
struct Part {
    first: u64,
    last: u64,
    more: bool,
}

/// A line number or a number of lines, or None for anything that is not one.
fn line_count(value: Option<&Value>) -> Option<u64> {
    let number = js::number(value).floor();
    (number >= 1.0 && number.is_finite()).then_some(number as u64)
}

/// An editor's copy of a file, held to the size and text checks a read from disk gets.
fn editor_text(editor: &dyn EditorFiles, path: &Path) -> Result<String, String> {
    let text = editor.read(path)?;
    if text.len() as u64 > MAX_READ_BYTES {
        return Err(format!(
            "That file is {} KB, over the {} KB a single read allows. Ask for part of it instead.",
            text.len() / 1024,
            MAX_READ_BYTES / 1024
        ));
    }
    if text.contains('\0') {
        return Err("That file is not text.".to_owned());
    }
    Ok(text)
}

/// `Number(args.expected) || 1`: how many places an edit means to change.
fn expected_count(args: &Value) -> f64 {
    Some(js::number(args.get("expected")))
        .filter(|count| *count != 0.0 && !count.is_nan())
        .unwrap_or(1.0)
}

impl ToolGroup for FilesGroup {
    fn group(&self) -> &'static str {
        "files"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    /// As `change` on the tools in `src/tools/files.ts`.
    fn file_change(&self, name: &str, args: &Value) -> Option<Value> {
        let workspace = self.channels.as_ref()?.workspace();
        match name {
            "write_file" => Some(json!({
                "workspaceId": workspace,
                "text": js::string_or_empty(args.get("content")),
            })),
            "edit_file" => Some(json!({
                "workspaceId": workspace,
                "find": js::string(args.get("find")),
                "text": js::string_or_empty(args.get("replace")),
                "times": expected_count(args),
            })),
            _ => None,
        }
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_outcome(name, args, ctx, text).text
    }

    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        match name {
            "read_file" => self.read_file(args, ctx, text),
            "write_file" => self.write_file(args, ctx, text),
            "lsp_diagnostics" => self.lsp_diagnostics(args),
            _ => self.edit_file(args, ctx, text),
        }
        .into()
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for FilesGroup {
    fn is_concurrent(&self, name: &str) -> bool {
        name == "read_file" || name == "lsp_diagnostics"
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        if name == "lsp_diagnostics" {
            return self.lsp_diagnostics(args).into();
        }
        self.read_file(args, ctx, text).into()
    }
}
