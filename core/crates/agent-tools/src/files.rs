//! `read_file`, `write_file` and `edit_file` from `app/src/tools/files.ts` for a headless host: over
//! `draggy_tools::files::FileOps` on disk, or through an editor that holds the files, unsaved changes included.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::project_memory::{find_memory, render_folder_rules};
use draggy_agent::resume::SearchStep;
use draggy_tools::files::{ContentKind, FileOps, apply_edit};
use draggy_tools::fs_guard::{Guard, MAX_READ_BYTES};
use serde_json::{Value, json};

use crate::patch_step;
use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::workspace::{NoCheckpoints, NoRecycler, WorkspaceContext, strip_verbatim, text};

/// The workspace id the file tools file everything under. A headless host has one folder, so one id.
const WORKSPACE: &str = "cli";

/// Text files as an editor holds them, unsaved changes included. Paths are absolute and already checked. Shared by
/// read-only calls that run at once.
pub trait EditorFiles: Send + Sync {
    fn can_read(&self) -> bool;
    fn can_write(&self) -> bool;
    fn read(&self, path: &Path) -> Result<String, String>;
    /// Returns the checkpoint that undoes the write, when the editor keeps one.
    fn write(&self, path: &Path, text: &str) -> Result<Option<i64>, String>;
}

/// The folders a workspace id may reach: always the one project folder.
type Roots = Box<dyn Fn(&str) -> Vec<PathBuf> + Send + Sync>;

pub struct FilesGroup {
    specs: Vec<ToolSpec>,
    workspace: WorkspaceContext,
    files: FileOps<NoCheckpoints, NoRecycler, Roots>,
    /// The editor's files, when it offers them; the tools then read and write through it.
    editor: Option<Box<dyn EditorFiles>>,
    /// Folders whose rules were given, lowercased. A registry is built per turn, so this is once per turn.
    ruled: Mutex<HashSet<String>>,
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
            ruled: Mutex::default(),
        }
    }

    pub fn with_editor(mut self, editor: Option<Box<dyn EditorFiles>>) -> Self {
        self.editor = editor;
        self
    }

    /// `folderRules` in `files.ts`: the closest `AGENTS.md` or `DRAGGY.md` below the root, the first time a file in its
    /// folder is touched. The root file is already in the prompt, so it is never given here.
    fn folder_rules(&self, path: &Path) -> String {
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
        let target = text(args, "path");
        let name = name_of(target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "reading".to_owned(),
            content: Some(format!("{} **{name}**", lookup.text("readingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            ..SearchStep::default()
        });
        match self.read_text(target) {
            Ok((path, contents)) => {
                patch_step(ctx.steps, &id, |step| {
                    step.is_complete = Some(true);
                    step.filepath = Some(path.display().to_string());
                    step.content = Some(format!("{} **{name}**", lookup.text("readFile")));
                    step.extra
                        .insert("lines".to_owned(), json!(contents.split('\n').count()));
                });
                Ok(format!(
                    "TOOL RESULT (read_file) {}:\n{contents}{}",
                    path.display(),
                    self.folder_rules(&path)
                ))
            }
            Err(error) => {
                failed_step(ctx.steps, &id, &error, None);
                Err(format!("TOOL RESULT (read_file): {error}"))
            }
        }
    }

    fn read_text(&self, target: &str) -> Result<(PathBuf, String), String> {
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
        let target = text(args, "path");
        let contents = text(args, "content");
        let name = name_of(target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "edit_file".to_owned(),
            content: Some(format!("{} **{name}**...", lookup.text("savingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            file_content: Some(contents.to_owned()),
            ..SearchStep::default()
        });
        match self.write_text(target, contents) {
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
                Ok(format!(
                    "TOOL RESULT (write_file): {} {}.{}",
                    if saved.created { "Created" } else { "Replaced" },
                    saved.path.display(),
                    self.folder_rules(&saved.path)
                ))
            }
            Err(error) => {
                failed_step(ctx.steps, &id, &error, None);
                Err(format!("TOOL RESULT (write_file): {error}"))
            }
        }
    }

    fn write_text(&self, target: &str, contents: &str) -> Result<Saved, String> {
        if let Some(editor) = self.editor(|editor| editor.can_write()) {
            let path = self.workspace.resolve(target, false, "write")?;
            let created = !path.exists();
            let checkpoint = editor.write(&path, contents)?;
            return Ok(Saved {
                path,
                created,
                checkpoint,
            });
        }
        let written = self
            .files
            .write(WORKSPACE, target, contents, None)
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
        let target = text(args, "path");
        let name = name_of(target);
        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "edit_file".to_owned(),
            content: Some(format!("{} **{name}**...", lookup.text("savingFile"))),
            is_complete: Some(false),
            filename: Some(name.to_owned()),
            ..SearchStep::default()
        });
        match self.edit_text(target, args) {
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
                Ok(format!(
                    "TOOL RESULT (edit_file): Replaced {} occurrence(s) in {}.{}",
                    changed.replaced,
                    changed.path.display(),
                    self.folder_rules(&changed.path)
                ))
            }
            Err(error) => {
                let content = format!("{} **{name}**", lookup.text("savingFile"));
                failed_step(ctx.steps, &id, &error, Some(content));
                Err(format!("TOOL RESULT (edit_file): {error}"))
            }
        }
    }

    fn edit_text(&self, target: &str, args: &Value) -> Result<Changed, String> {
        let find = text(args, "find");
        let replace = text(args, "replace");
        let expected = args
            .get("expected")
            .and_then(|value| {
                value
                    .as_i64()
                    .or_else(|| value.as_str()?.trim().parse().ok())
            })
            .filter(|count| *count != 0)
            .unwrap_or(1);
        if let Some(editor) = self.editor(|editor| editor.can_read() && editor.can_write()) {
            let path = self.workspace.resolve(target, true, "edit")?;
            let before = editor_text(editor, &path)?;
            let applied =
                apply_edit(&before, find, replace, expected).map_err(|error| error.to_string())?;
            let checkpoint = editor.write(&path, &applied.next)?;
            return Ok(Changed {
                path,
                checkpoint,
                replaced: applied.replaced,
                before,
                after: applied.next,
            });
        }
        let edited = self
            .files
            .edit(WORKSPACE, target, find, replace, expected, None)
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

/// Where a write landed, and the checkpoint that undoes it when the editor keeps one.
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
        step.extra.insert("reason".to_owned(), json!(reason));
        if let Some(content) = content {
            step.content = Some(content);
        }
    });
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

impl ToolGroup for FilesGroup {
    fn group(&self) -> &'static str {
        "files"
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
        name == "read_file"
    }

    fn run_concurrent(
        &self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.read_file(args, ctx, text).into()
    }
}
