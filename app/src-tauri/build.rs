use tauri_build::{AppManifest, Attributes};

fn main() {
    // tauri-build 2.8 links the app manifest (with its comctl32 v6 dependency) into every target,
    // test binaries included, so the manifest link args this file used to add are gone: adding them
    // as well embeds the manifest twice and the MSVC linker stops with CVT1100, duplicate resource.
    // Listing the commands makes Tauri generate `allow-ipc-open`, `allow-ipc-invoke` and the others, which the
    // capability file grants to the main window only.
    let manifest = AppManifest::new().commands(&[
        "ipc_open",
        "ipc_invoke",
        "ipc_send",
        "ipc_stage",
        "gateway_info",
    ]);
    tauri_build::try_build(Attributes::new().app_manifest(manifest))
        .expect("failed to run the Tauri build step");
}
