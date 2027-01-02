//! The language servers Draggy starts when it finds them on PATH, one per language, and how each is told to stay
//! away from the project's own code where it can.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use draggy_tools::files::SKIPPED_DIRS;
use serde_json::{Value, json};

/// Files with when each was last changed and its size.
pub type Stamps = HashMap<PathBuf, (Option<SystemTime>, u64)>;

/// Files other than sources that decide how gopls and pyright read a project.
const PROJECT_FILES: [&str; 5] = [
    "go.mod",
    "go.sum",
    "go.work",
    "pyproject.toml",
    "pyrightconfig.json",
];

/// One language server: the program to find on PATH, its arguments and the files it checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Server {
    /// A stable id for settings and logs.
    pub id: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// File extensions, lowercase and without the dot.
    pub extensions: &'static [&'static str],
    /// The server runs code from the project to answer: the project's own TypeScript, or the Python of its virtual
    /// environment. With the sandbox on it does not start on this computer.
    pub runs_project_code: bool,
}

pub const SERVERS: &[Server] = &[
    Server {
        id: "rust-analyzer",
        program: "rust-analyzer",
        args: &[],
        extensions: &["rs"],
        runs_project_code: false,
    },
    Server {
        id: "typescript-language-server",
        program: "typescript-language-server",
        args: &["--stdio"],
        extensions: &["ts", "tsx", "js", "jsx", "mts", "cts", "mjs", "cjs"],
        runs_project_code: true,
    },
    Server {
        id: "pyright",
        program: "pyright-langserver",
        args: &["--stdio"],
        extensions: &["py", "pyi"],
        runs_project_code: true,
    },
    Server {
        id: "gopls",
        program: "gopls",
        args: &[],
        extensions: &["go"],
        runs_project_code: false,
    },
    Server {
        id: "clangd",
        program: "clangd",
        args: &["--background-index=false"],
        extensions: &["c", "h", "cc", "cpp", "cxx", "hpp", "hh", "hxx"],
        runs_project_code: false,
    },
];

impl Server {
    /// The server for a file, by its extension.
    pub fn for_path(path: &Path) -> Option<&'static Server> {
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        SERVERS
            .iter()
            .find(|server| server.extensions.contains(&extension.as_str()))
    }

    /// The `languageId` the server expects in `didOpen`.
    pub fn language_id(&self, path: &Path) -> &'static str {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match (self.id, extension.as_str()) {
            ("rust-analyzer", _) => "rust",
            ("typescript-language-server", "tsx") => "typescriptreact",
            ("typescript-language-server", "jsx") => "javascriptreact",
            ("typescript-language-server", "js" | "mjs" | "cjs") => "javascript",
            ("typescript-language-server", _) => "typescript",
            ("pyright", _) => "python",
            ("gopls", _) => "go",
            ("clangd", "c" | "h") => "c",
            _ => "cpp",
        }
    }

    /// Options sent with `initialize`. rust-analyzer runs neither build scripts nor proc macros and never runs
    /// `cargo check`, so a check reads the code without building it.
    pub fn initialization_options(&self) -> Value {
        match self.id {
            "rust-analyzer" => json!({
                "cargo": { "buildScripts": { "enable": false } },
                "procMacro": { "enable": false },
                "checkOnSave": false,
                "check": { "workspace": false },
            }),
            _ => Value::Null,
        }
    }

    /// Whether the server says when it has loaded the project. Until then its answers are empty, whatever is in the file.
    pub fn reports_loading(&self) -> bool {
        self.id == "rust-analyzer"
    }

    /// The files under `root` the server has to be told about when they change: gopls and pyright leave watching the
    /// disk to the editor. Empty for the others, which watch it themselves or read it again for each check.
    pub fn stamps(&self, root: &Path) -> Stamps {
        let mut found = Stamps::new();
        if matches!(self.id, "gopls" | "pyright") {
            self.walk(root, &mut found);
        }
        found
    }

    fn walk(&self, folder: &Path, found: &mut Stamps) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    if !SKIPPED_DIRS.contains(&&*name) {
                        self.walk(&path, found);
                    }
                }
                Ok(kind) if kind.is_file() => {
                    let ours = PROJECT_FILES.contains(&&*name)
                        || Self::for_path(&path).is_some_and(|server| server.id == self.id);
                    if ours && let Ok(about) = entry.metadata() {
                        found.insert(path, (about.modified().ok(), about.len()));
                    }
                }
                _ => {}
            }
        }
    }

    /// Variables for the server's process. gopls keeps to the installed Go, downloads nothing and builds no cgo.
    pub fn environment(&self) -> Vec<(&'static str, &'static str)> {
        match self.id {
            "gopls" => vec![
                ("GOTOOLCHAIN", "local"),
                ("GOPROXY", "off"),
                ("GOFLAGS", "-mod=mod"),
                ("CGO_ENABLED", "0"),
            ],
            _ => Vec::new(),
        }
    }
}

/// Finds a program on PATH, with Windows' executable extensions.
pub fn find_on_path(program: &str) -> Option<PathBuf> {
    find_in(program, std::env::var_os("PATH")?, extensions())
}

fn extensions() -> Vec<String> {
    if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_owned())
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    } else {
        vec![String::new()]
    }
}

fn find_in(program: &str, path: OsString, extensions: Vec<String>) -> Option<PathBuf> {
    std::env::split_paths(&path).find_map(|folder| {
        extensions.iter().find_map(|extension| {
            let candidate = folder.join(format!("{program}{extension}"));
            candidate.is_file().then_some(candidate)
        })
    })
}

/// Each server with where it was found, for Settings.
pub fn available() -> Vec<(&'static Server, Option<PathBuf>)> {
    SERVERS
        .iter()
        .map(|server| (server, find_on_path(server.program)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_goes_to_its_language_server() {
        let server = |name: &str| Server::for_path(Path::new(name)).map(|server| server.id);
        assert_eq!(server("src/main.rs"), Some("rust-analyzer"));
        assert_eq!(server("App.TSX"), Some("typescript-language-server"));
        assert_eq!(server("tool.py"), Some("pyright"));
        assert_eq!(server("main.go"), Some("gopls"));
        assert_eq!(server("vm.hpp"), Some("clangd"));
        assert_eq!(server("README.md"), None);
        assert_eq!(server("Makefile"), None);
    }

    #[test]
    fn a_file_gets_the_language_id_its_server_expects() {
        let id = |name: &str| {
            let path = Path::new(name);
            Server::for_path(path).map(|server| server.language_id(path))
        };
        assert_eq!(id("a.tsx"), Some("typescriptreact"));
        assert_eq!(id("a.mjs"), Some("javascript"));
        assert_eq!(id("a.h"), Some("c"));
        assert_eq!(id("a.cc"), Some("cpp"));
    }

    #[test]
    fn a_program_is_found_on_path_with_its_extension() {
        let folder = tempfile::tempdir().expect("temp dir");
        let name = if cfg!(windows) {
            "fake-ls.cmd"
        } else {
            "fake-ls"
        };
        std::fs::write(folder.path().join(name), "").expect("write");
        let ext = if cfg!(windows) {
            vec![".exe".to_owned(), ".cmd".to_owned()]
        } else {
            vec![String::new()]
        };
        let path = OsString::from(folder.path());
        assert_eq!(
            find_in("fake-ls", path.clone(), ext.clone()),
            Some(folder.path().join(name))
        );
        assert_eq!(find_in("missing-ls", path, ext), None);
    }
}
