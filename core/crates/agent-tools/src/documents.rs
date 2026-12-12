//! `create_file` from `app/src/tools/builtin.ts`: a file the model makes for the user, written into one folder.
//! The name rule is `generated_name` in `app/src-tauri/src/ipc/files.rs`.

use std::fs;
use std::path::{Path, PathBuf};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_documents::office_files::{is_executable_name, write_generated_file};
use serde_json::{Value, json};

use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};
use crate::{js, patch_step};

/// Prints a PDF from Markdown or HTML. The app prints through its webview, so a host without one passes none.
pub trait PdfWriter {
    fn write_pdf(&mut self, path: &Path, content: &str) -> Result<(), String>;
}

pub struct DocumentsGroup {
    specs: Vec<ToolSpec>,
    folder: PathBuf,
    in_chat_folder: bool,
    pdf: Option<Box<dyn PdfWriter>>,
}

impl DocumentsGroup {
    /// Files go to `folder`. `in_chat_folder` says it is the chat's own folder, where `run_command` runs.
    pub fn new(folder: PathBuf, in_chat_folder: bool) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/documents.json")),
            folder,
            in_chat_folder,
            pdf: None,
        }
    }

    pub fn with_pdf_writer(mut self, writer: Box<dyn PdfWriter>) -> Self {
        self.pdf = Some(writer);
        self
    }

    fn write(&mut self, filename: &str, content: &str) -> Result<PathBuf, String> {
        let safe = validate_generated_name(filename)?;
        fs::create_dir_all(&self.folder).map_err(|error| error.to_string())?;
        let path = self.folder.join(&safe);
        if is_pdf(&safe) {
            let writer = self.pdf.as_mut().ok_or_else(|| {
                "PDF files cannot be made here. Use .docx or .md instead.".to_owned()
            })?;
            writer.write_pdf(&path, content)?;
        } else {
            write_generated_file(&path, content).map_err(|error| error.to_string())?;
        }
        Ok(path)
    }
}

/// The last part of a name the way Node's `path.basename` gives it, for either slash.
fn base_name(text: &str) -> &str {
    text.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

fn is_pdf(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// The bare name a generated file is saved under, or why the name is refused.
pub fn validate_generated_name(filename: &str) -> Result<String, String> {
    let safe = base_name(filename);
    // On Windows a colon names a drive (`D:x.md` joins to that drive's current folder) or an NTFS stream.
    if safe.is_empty() || safe == "." || safe == ".." || safe.contains(':') {
        return Err("That file name is not usable.".to_owned());
    }
    if is_executable_name(safe) {
        return Err(format!(
            "Refused to write {safe}: Draggy does not create executable or script files that Windows would run on a double-click. Use a .txt or .md extension instead."
        ));
    }
    Ok(safe.to_owned())
}

impl ToolGroup for DocumentsGroup {
    fn group(&self) -> &'static str {
        "files"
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
        let filename = js::string(args.get("filename"));
        let content = js::string(args.get("content"));
        let creating = format!("{} **{filename}**", text.text("creatingFile"));
        let open = ctx
            .steps
            .iter_mut()
            .find(|step| step.kind == "create_file" && step.is_complete != Some(true));
        let step_id = match open {
            Some(step) => {
                step.content = Some(creating);
                step.filename = Some(filename.clone());
                step.extra.insert("fileContent".to_owned(), json!(content));
                step.id.clone().unwrap_or_default()
            }
            None => {
                let id = ctx.new_id();
                let mut step = SearchStep {
                    id: Some(id.clone()),
                    kind: "create_file".to_owned(),
                    content: Some(creating),
                    is_complete: Some(false),
                    filename: Some(filename.clone()),
                    filepath: Some(String::new()),
                    ..SearchStep::default()
                };
                step.extra.insert("fileContent".to_owned(), json!(content));
                ctx.steps.push(step);
                id
            }
        };

        match self.write(&filename, &content) {
            Err(error) => {
                patch_step(ctx.steps, &step_id, |step| {
                    step.content =
                        Some(format!("{} **{filename}**", text.text("createFileFailed")));
                    step.is_complete = Some(true);
                    step.kind = "error".to_owned();
                    step.extra.insert("reason".to_owned(), json!(error));
                });
                format!("TOOL RESULT (create_file): Failed to create file: {error}")
            }
            Ok(path) => {
                let filepath = path.to_string_lossy().into_owned();
                patch_step(ctx.steps, &step_id, |step| {
                    step.filepath = Some(filepath.clone());
                    step.content = Some(format!("{} **{filename}**", text.text("createdFile")));
                    step.is_complete = Some(true);
                });
                let place = if self.in_chat_folder {
                    " It is in this chat's folder, where run_command runs, so use the bare file name there."
                } else {
                    ""
                };
                format!(
                    "TOOL RESULT (create_file): Saved to {filepath}.{place} Mention the file in your reply so the user knows it was created."
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_names_lose_folders_and_refuse_scripts() {
        assert_eq!(
            validate_generated_name("../../a/notes.md").unwrap(),
            "notes.md"
        );
        assert_eq!(validate_generated_name(r"C:\x\y.txt").unwrap(), "y.txt");
        for unusable in ["", ".", "..", "a/..", "D:x.md", "a.md:stream"] {
            assert_eq!(
                validate_generated_name(unusable).unwrap_err(),
                "That file name is not usable.",
                "{unusable}"
            );
        }
        let refused = validate_generated_name("run.bat").unwrap_err();
        assert!(refused.starts_with("Refused to write run.bat: Draggy does not create executable"));
    }
}
