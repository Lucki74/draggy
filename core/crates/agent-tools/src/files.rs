//! `read_file`, `write_file` and `edit_file` from `app/src/tools/files.ts` for a headless host: over
//! `draggy_tools::files::FileOps` on disk, or through an editor that holds the files, unsaved changes included.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::project_memory::{find_memory, render_folder_rules};
use draggy_tools::files::{ContentKind, FileOps, apply_edit};
use draggy_tools::fs_guard::{Guard, MAX_READ_BYTES};
use serde_json::Value;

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
    fn write(&self, path: &Path, text: &str) -> Result<(), String>;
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

    fn read_file(&self, args: &Value) -> Result<String, String> {
        if let Some(editor) = self.editor(|editor| editor.can_read()) {
            let read = self
                .workspace
                .resolve(text(args, "path"), true, "read")
                .and_then(|path| Ok((editor_text(editor, &path)?, path)));
            return match read {
                Ok((contents, path)) => Ok(format!(
                    "TOOL RESULT (read_file) {}:\n{contents}{}",
                    path.display(),
                    self.folder_rules(&path)
                )),
                Err(error) => Err(format!("TOOL RESULT (read_file): {error}")),
            };
        }
        match self.files.read(WORKSPACE, text(args, "path")) {
            Ok(opened) if opened.kind == ContentKind::Text => Ok(format!(
                "TOOL RESULT (read_file) {}:\n{}{}",
                opened.path.display(),
                opened.text,
                self.folder_rules(&opened.path)
            )),
            Ok(opened) => Err(format!(
                "TOOL RESULT (read_file): {} is not a text file.",
                opened.path.display()
            )),
            Err(error) => Err(format!("TOOL RESULT (read_file): {error}")),
        }
    }

    fn write_file(&self, args: &Value) -> Result<String, String> {
        let contents = text(args, "content");
        if let Some(editor) = self.editor(|editor| editor.can_write()) {
            let written = self
                .workspace
                .resolve(text(args, "path"), false, "write")
                .and_then(|path| {
                    let created = !path.exists();
                    editor.write(&path, contents)?;
                    Ok((created, path))
                });
            return match written {
                Ok((created, path)) => Ok(format!(
                    "TOOL RESULT (write_file): {} {}.{}",
                    if created { "Created" } else { "Replaced" },
                    path.display(),
                    self.folder_rules(&path)
                )),
                Err(error) => Err(format!("TOOL RESULT (write_file): {error}")),
            };
        }
        match self
            .files
            .write(WORKSPACE, text(args, "path"), contents, None)
        {
            Ok(written) => Ok(format!(
                "TOOL RESULT (write_file): {} {}.{}",
                if written.created {
                    "Created"
                } else {
                    "Replaced"
                },
                written.path.display(),
                self.folder_rules(&written.path)
            )),
            Err(error) => Err(format!("TOOL RESULT (write_file): {error}")),
        }
    }

    fn edit_file(&self, args: &Value) -> Result<String, String> {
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
            let edited = self
                .workspace
                .resolve(text(args, "path"), true, "edit")
                .and_then(|path| {
                    let current = editor_text(editor, &path)?;
                    let applied = apply_edit(
                        &current,
                        text(args, "find"),
                        text(args, "replace"),
                        expected,
                    )
                    .map_err(|error| error.to_string())?;
                    editor.write(&path, &applied.next)?;
                    Ok((applied.replaced, path))
                });
            return match edited {
                Ok((replaced, path)) => Ok(format!(
                    "TOOL RESULT (edit_file): Replaced {replaced} occurrence(s) in {}.{}",
                    path.display(),
                    self.folder_rules(&path)
                )),
                Err(error) => Err(format!("TOOL RESULT (edit_file): {error}")),
            };
        }
        let edited = self.files.edit(
            WORKSPACE,
            text(args, "path"),
            text(args, "find"),
            text(args, "replace"),
            expected,
            None,
        );
        match edited {
            Ok(edited) => Ok(format!(
                "TOOL RESULT (edit_file): Replaced {} occurrence(s) in {}.{}",
                edited.replaced,
                edited.path.display(),
                self.folder_rules(&edited.path)
            )),
            Err(error) => Err(format!("TOOL RESULT (edit_file): {error}")),
        }
    }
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
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        match name {
            "read_file" => self.read_file(args),
            "write_file" => self.write_file(args),
            _ => self.edit_file(args),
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
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.read_file(args).into()
    }
}
