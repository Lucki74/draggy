//! Keeps the browser pane out of the main capability. Tauri grants a capability to every webview of
//! a window listed in `windows`, so the pane webviews must be reached by label only.

use std::path::Path;

use serde_json::Value;

fn capabilities() -> Vec<(String, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    let mut found: Vec<_> = std::fs::read_dir(&dir)
        .expect("capabilities dir is readable")
        .map(|entry| entry.expect("capability entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).expect("capability is readable");
            (
                name,
                serde_json::from_str(&text).expect("capability is JSON"),
            )
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn by_name<'a>(all: &'a [(String, Value)], name: &str) -> &'a Value {
    &all.iter()
        .find(|(file, _)| file == name)
        .expect("capability file exists")
        .1
}

#[test]
fn main_capability_applies_to_the_main_webview_only() {
    let all = capabilities();
    let main = by_name(&all, "main.json");
    assert_eq!(strings(main, "webviews"), ["main"]);
    assert!(
        strings(main, "windows").is_empty(),
        "windows would extend it to the pane"
    );
    let permissions = strings(main, "permissions");
    assert!(permissions.iter().any(|p| p == "allow-ipc-invoke"));
    assert!(permissions.iter().any(|p| p == "allow-ipc-send"));
    assert!(permissions.iter().any(|p| p == "allow-gateway-info"));
}

/// A command in the invoke handler with no grant fails at runtime with "not allowed".
#[test]
fn every_registered_command_is_granted_to_main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let lib = std::fs::read_to_string(root.join("src/lib.rs")).expect("lib.rs is readable");
    let start =
        lib.find("generate_handler![").expect("invoke handler") + "generate_handler![".len();
    let list = &lib[start..start + lib[start..].find(']').expect("handler list ends")];
    let all = capabilities();
    let permissions = strings(by_name(&all, "main.json"), "permissions");
    for path in list.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let command = path.rsplit("::").next().unwrap();
        let grant = format!("allow-{}", command.replace('_', "-"));
        assert!(permissions.contains(&grant), "main.json lacks {grant}");
    }
}

#[test]
fn no_capability_reaches_the_pane_through_its_window() {
    for (file, value) in capabilities() {
        assert!(
            !strings(&value, "windows")
                .iter()
                .any(|w| w == "main" || w == "*"),
            "{file} lists the main window, which every pane webview inherits"
        );
        assert!(
            !strings(&value, "webviews").iter().any(|w| w == "*"),
            "{file} matches every webview"
        );
    }
}

#[test]
fn pane_capability_grants_nothing() {
    let all = capabilities();
    let pane = by_name(&all, "browser-pane.json");
    assert_eq!(strings(pane, "webviews"), ["browser-pane*"]);
    assert!(strings(pane, "windows").is_empty());
    assert!(strings(pane, "permissions").is_empty());
}

#[test]
fn only_the_main_pane_and_splash_capabilities_name_a_webview() {
    let all = capabilities();
    let named: Vec<_> = all
        .iter()
        .filter(|(_, value)| !strings(value, "webviews").is_empty())
        .map(|(file, _)| file.as_str())
        .collect();
    assert_eq!(
        named,
        [
            "browser-pane.json",
            "browser-popout-bar.json",
            "main.json",
            "splash.json"
        ]
    );
}

/// The splash reads its state and skips; `ipc_invoke` limits it to splash channels, and it gets no
/// send, stage, opener or dialog.
#[test]
fn splash_capability_is_the_splash_webview_only() {
    let all = capabilities();
    let splash = by_name(&all, "splash.json");
    assert_eq!(strings(splash, "webviews"), ["splash"]);
    assert!(strings(splash, "windows").is_empty());
    let permissions = strings(splash, "permissions");
    for denied in [
        "allow-ipc-open",
        "allow-ipc-send",
        "allow-ipc-stage",
        "opener:default",
        "dialog:default",
    ] {
        assert!(
            !permissions.iter().any(|p| p == denied),
            "splash.json grants {denied}"
        );
    }
}

/// Links, files and dialogs are channels of `ipc_invoke`, so main holds no plugin command that opens, reads or writes.
#[test]
fn main_gets_no_plugin_command_beyond_its_title_bar_and_zoom() {
    let all = capabilities();
    let mut granted: Vec<_> = strings(by_name(&all, "main.json"), "permissions")
        .into_iter()
        .filter(|permission| permission.contains(':'))
        .collect();
    granted.sort();
    assert_eq!(
        granted,
        [
            "core:event:allow-listen",
            "core:event:allow-unlisten",
            "core:webview:allow-internal-toggle-devtools",
            "core:webview:allow-set-webview-zoom",
            "core:window:allow-close",
            "core:window:allow-internal-toggle-maximize",
            "core:window:allow-is-fullscreen",
            "core:window:allow-is-maximized",
            "core:window:allow-minimize",
            "core:window:allow-start-dragging",
            "core:window:allow-toggle-maximize",
            "notification:allow-is-permission-granted",
        ]
    );
}

/// The notification plugin's init script asks `is_permission_granted` on every Linux and macOS page
/// load. Notifications are sent from Rust, so main gets that one read and nothing else.
#[test]
fn main_gets_only_the_notification_permission_check() {
    for (file, value) in capabilities() {
        let notification: Vec<_> = strings(&value, "permissions")
            .into_iter()
            .filter(|p| p.starts_with("notification:"))
            .collect();
        let expected: &[&str] = if file == "main.json" {
            &["notification:allow-is-permission-granted"]
        } else {
            &[]
        };
        assert_eq!(notification, expected, "{file}");
    }
}
