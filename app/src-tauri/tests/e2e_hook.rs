//! Keeps the e2e dialog hook out of release builds: tests run with debug assertions on, so the source is checked instead.

use std::path::Path;

fn source(rel: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .expect("source is readable")
        .replace("\r\n", "\n")
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("src dir is readable") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn the_dialog_hook_reads_its_variable_only_in_debug_builds() {
    let hook = source("src/ipc/e2e_dialog.rs");
    let read = hook
        .find("DRAGGY_E2E_DIALOG\")")
        .expect("the hook reads DRAGGY_E2E_DIALOG");
    let gate = hook[..read]
        .rfind("#[cfg(debug_assertions)]\npub(crate) fn answer()")
        .expect("the read sits in the debug_assertions answer()");
    assert!(
        !hook[gate..read].contains("\n}\n"),
        "the read must be inside the gated function"
    );
    assert!(
        hook.contains("#[cfg(not(debug_assertions))]\npub(crate) fn answer() -> Option<PathBuf> {\n    None\n}"),
        "release builds must answer None"
    );
}

#[test]
fn nothing_else_reads_the_dialog_variable() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let readers: Vec<_> = files
        .iter()
        .filter(|path| {
            std::fs::read_to_string(path).is_ok_and(|text| text.contains("DRAGGY_E2E_DIALOG"))
        })
        .filter(|path| !path.ends_with("e2e_dialog.rs"))
        .collect();
    assert!(
        readers.is_empty(),
        "only e2e_dialog.rs may read it: {readers:?}"
    );
}
