//! Adds to a command's result the files a person may want to see that appeared in its folder meanwhile.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use draggy_tools::new_files::{NewFiles, Which, new_files};
use serde_json::{Value, json};

/// A command that is about to run in `root`: a project's folder, or the chat's own.
pub struct Look {
    root: PathBuf,
    /// The name `files:read` and Open know the folder by.
    workspace: String,
    which: Which,
    started: SystemTime,
}

impl Look {
    pub fn start(root: &Path, workspace: &str, own_folder_of: Option<&str>) -> Self {
        let (workspace, which) = match own_folder_of {
            Some(chat) => (format!("chat:{chat}"), Which::CreatedOrChanged),
            None => (workspace.to_owned(), Which::Created),
        };
        Self {
            root: root.to_path_buf(),
            workspace,
            which,
            started: SystemTime::now(),
        }
    }

    /// Looks only after a command that ended well. One that failed or still runs has nothing finished to show.
    pub async fn end(self, mut result: Value) -> Value {
        if result["success"] != true || result["detached"] == true || result["background"] == true {
            return result;
        }
        let workspace = self.workspace;
        let found = tauri::async_runtime::spawn_blocking(move || {
            new_files(&self.root, self.started, self.which)
        })
        .await;
        if let Ok(Some(found)) = found
            && !found.files.is_empty()
        {
            result["files"] = listed(&found, &workspace);
        }
        result
    }
}

fn listed(found: &NewFiles, workspace: &str) -> Value {
    let files: Vec<Value> = found
        .files
        .iter()
        .map(|path| json!({ "path": path.to_string_lossy(), "workspaceId": workspace }))
        .collect();
    if found.more {
        json!({ "files": files, "more": true })
    } else {
        json!({ "files": files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn after(result: Value, own_folder_of: Option<&str>) -> Value {
        let dir = tempfile::tempdir().expect("a folder");
        let look = Look::start(dir.path(), "p1", own_folder_of);
        std::fs::write(dir.path().join("chart.png"), "x").expect("a file");
        look.end(result).await["files"].clone()
    }

    /// A look on a busy computer may take longer than its command waits, so it gets a few tries.
    async fn listed_after(own_folder_of: Option<&str>) -> Value {
        for _ in 0..10 {
            let files = after(json!({ "success": true }), own_folder_of).await;
            if !files.is_null() {
                return files;
            }
        }
        panic!("no file was listed");
    }

    #[tokio::test]
    async fn a_command_that_ended_well_lists_its_files_under_the_folder_they_open_from() {
        let files = listed_after(None).await;
        assert_eq!(files["files"][0]["workspaceId"], "p1");
        let path = files["files"][0]["path"].as_str().expect("a path");
        assert!(path.ends_with("chart.png"), "{path}");
        let files = listed_after(Some("c1")).await;
        assert_eq!(files["files"][0]["workspaceId"], "chat:c1");
    }

    #[tokio::test]
    async fn a_command_that_failed_or_still_runs_lists_none() {
        for result in [
            json!({ "success": false, "exitCode": 1 }),
            json!({ "success": true, "detached": true }),
            json!({ "success": true, "background": true }),
        ] {
            assert_eq!(after(result, None).await, Value::Null);
        }
    }
}
