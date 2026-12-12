//! Project instructions from `AGENTS.md` or `DRAGGY.md`, the closest file winning. Port of `src/project/memory.ts`;
//! the caller reads the files, so this stays pure.

use crate::compaction::utf16_prefix;
use crate::js::trim_js;

/// The names a project instructions file goes by, in the order they are looked for in each folder.
pub const MEMORY_NAMES: [&str; 2] = ["AGENTS.md", "DRAGGY.md"];

/// How much of a memory file is carried in every prompt, in UTF-16 units.
pub const MAX_MEMORY_CHARS: usize = 8000;

/// The project's own instructions file, rendered into the prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectMemory {
    /// Where it was found, relative to the project folder.
    pub path: String,
    pub text: String,
}

fn normalise(value: &str) -> String {
    value.replace('\\', "/").trim_end_matches('/').to_string()
}

/// The folders from `root` down to `target`, or none when `target` is not under `root`. Compared without case.
fn segments_between(root: &str, target: &str) -> Vec<String> {
    let from = normalise(root);
    let to = normalise(target);
    let under =
        to.is_char_boundary(from.len()) && to[..from.len()].to_lowercase() == from.to_lowercase();
    if !under {
        return Vec::new();
    }
    to[from.len()..]
        .split('/')
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// `memoryCandidates`: every place a memory file could be for `target`, closest first, ending at the root.
pub fn memory_candidates(root: &str, target: Option<&str>) -> Vec<String> {
    let mut folders = vec![String::new()];
    if let Some(target) = target {
        let parts = segments_between(root, target);
        // The last part is the file itself, which is not a folder to look in.
        let mut walked = String::new();
        for part in parts.iter().take(parts.len().saturating_sub(1)) {
            walked = if walked.is_empty() {
                part.clone()
            } else {
                format!("{walked}/{part}")
            };
            folders.push(walked.clone());
        }
    }
    folders
        .iter()
        .rev()
        .flat_map(|folder| {
            MEMORY_NAMES.iter().map(move |name| {
                if folder.is_empty() {
                    (*name).to_string()
                } else {
                    format!("{folder}/{name}")
                }
            })
        })
        .collect()
}

/// `findMemory`: the first memory file that exists and is not blank, closest to `target` first. `read` returns a
/// file's text by its path relative to the project, or `None` when it cannot be read.
pub fn find_memory(
    read: &mut dyn FnMut(&str) -> Option<String>,
    root: &str,
    target: Option<&str>,
) -> Option<ProjectMemory> {
    memory_candidates(root, target)
        .into_iter()
        .find_map(|candidate| {
            let text = read(&candidate)?;
            let trimmed = trim_js(&text);
            (!trimmed.is_empty()).then(|| ProjectMemory {
                text: utf16_prefix(trimmed, MAX_MEMORY_CHARS).to_string(),
                path: candidate,
            })
        })
}

/// `renderMemory`: the project's instructions file, which outranks Draggy's own habits.
pub fn render_memory(memory: &ProjectMemory) -> String {
    let path = &memory.path;
    let text = &memory.text;
    format!(
        r##"PROJECT INSTRUCTIONS ({path})

The user keeps this file in the project for whoever works in it, and it outranks your own habits. Follow it. If it is wrong or out of date, say so rather than quietly doing something else.

{text}"##
    )
}

/// `renderFolderRules`: what a folder deeper in the project says, once something there is touched.
pub fn render_folder_rules(memory: &ProjectMemory) -> String {
    format!(
        "\n\nRULES FOR THIS FOLDER ({}):\n{}",
        memory.path, memory.text
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn candidates_run_from_the_files_folder_up_to_the_root() {
        assert_eq!(
            memory_candidates("C:\\proj", None),
            ["AGENTS.md", "DRAGGY.md"]
        );
        assert_eq!(
            memory_candidates("C:\\Proj\\", Some("c:/proj/pkg/src/a.ts")),
            [
                "pkg/src/AGENTS.md",
                "pkg/src/DRAGGY.md",
                "pkg/AGENTS.md",
                "pkg/DRAGGY.md",
                "AGENTS.md",
                "DRAGGY.md",
            ]
        );
        // A target outside the project looks at the root only.
        assert_eq!(
            memory_candidates("/home/me/proj", Some("/tmp/a.ts")),
            ["AGENTS.md", "DRAGGY.md"]
        );
    }

    #[test]
    fn the_closest_file_with_text_wins() {
        let files: HashMap<&str, &str> = HashMap::from([
            ("AGENTS.md", "root rules"),
            ("pkg/AGENTS.md", "  \n "),
            ("pkg/DRAGGY.md", "\n pkg rules \n"),
        ]);
        let mut read = |path: &str| files.get(path).map(|text| (*text).to_string());
        let found = find_memory(&mut read, "/p", Some("/p/pkg/src/a.ts")).unwrap();
        assert_eq!(
            found,
            ProjectMemory {
                path: "pkg/DRAGGY.md".into(),
                text: "pkg rules".into()
            }
        );
        assert_eq!(
            render_folder_rules(&found),
            "\n\nRULES FOR THIS FOLDER (pkg/DRAGGY.md):\npkg rules"
        );
        let root = find_memory(&mut read, "/p", None).unwrap();
        assert_eq!(root.path, "AGENTS.md");
        assert_eq!(find_memory(&mut |_: &str| None, "/p", None), None);
    }

    #[test]
    fn a_long_file_is_cut_to_the_cap() {
        let long = "a".repeat(MAX_MEMORY_CHARS + 10);
        let found = find_memory(&mut |_: &str| Some(long.clone()), "/p", None).unwrap();
        assert_eq!(found.text.len(), MAX_MEMORY_CHARS);
    }
}
