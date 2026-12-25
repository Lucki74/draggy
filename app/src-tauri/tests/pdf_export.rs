//! Exports PDFs through the app's real hidden window on macOS, where WebKit loads and prints them. WebKit needs the
//! main thread, which the test harness keeps for itself, so this target has its own `main`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    let home = tempfile::tempdir().expect("temp home");
    // SAFETY: nothing else runs yet. It keeps the web view's storage out of the real Library folder.
    unsafe { std::env::set_var("CFFIXED_USER_HOME", home.path()) };
    let mut context = draggy_win::context();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .build(context)
        .expect("the app builds");
    // A case that panics or hangs must fail the test, not leave it running.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(120));
        eprintln!("FAILED the cases did not finish in time");
        std::process::exit(1);
    });
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let failures = export::run(&handle, home.path()).await;
        for failure in &failures {
            eprintln!("FAILED {failure}");
        }
        println!("pdf_export: {} failed", failures.len());
        drop(home);
        std::process::exit(i32::from(!failures.is_empty()));
    });
    app.run(|app, event| match event {
        tauri::RunEvent::Ready => {
            let _ = app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        }
        // Closing the last print window would end the app, and the test with it, before the cases have run.
        tauri::RunEvent::ExitRequested { api, .. } => api.prevent_exit(),
        _ => {}
    });
}

#[cfg(target_os = "macos")]
mod export {
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use draggy_win::ipc::pdf_writer::write_pdf;
    use tauri::AppHandle;

    /// How long a leak gets to reach the listener. WebKit asked within a second in every case that leaked.
    const LEAK_WAIT: Duration = Duration::from_millis(1500);

    pub async fn run(app: &AppHandle, folder: &Path) -> Vec<String> {
        let mut failures = Vec::new();
        for (name, page) in OFFLINE {
            if let Err(why) = stays_offline(app, folder, page).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        if let Err(why) = exports_back_to_back(app, folder).await {
            failures.push(format!("exports back to back: {why}"));
        }
        failures
    }

    /// Nothing waits between these, so each window opens while the last one is still closing. Without the wait in
    /// `write_pdf` one of the first seven failed in every run.
    async fn exports_back_to_back(app: &AppHandle, folder: &Path) -> Result<(), String> {
        let path = folder.join("again.pdf");
        for turn in 1..=20 {
            write_pdf(app, &path, "# Title")
                .await
                .map_err(|error| format!("export {turn}: {error}"))?;
        }
        Ok(())
    }

    /// Pages that try to reach `{site}` while they are printed.
    const OFFLINE: [(&str, &str); 7] = [
        (
            "an image",
            r#"<html><head></head><body>text<img src="{site}/a"></body></html>"#,
        ),
        (
            "an image behind a head tag in a comment",
            r#"<!doctype html><!-- <head> --><html><head></head><body>text<img src="{site}/a"></body></html>"#,
        ),
        (
            "an image behind a head tag that ends inside an attribute",
            r#"<html><head title="> "></head><body>text<img src="{site}/a"></body></html>"#,
        ),
        (
            "an image before the head tag",
            r#"<html><img src="{site}/a"><head></head><body>text</body></html>"#,
        ),
        (
            "an event handler",
            r#"<!-- <head> --><html><head></head><body>text<img src="data:," onerror="new Image().src='{site}/a'"></body></html>"#,
        ),
        (
            "a redirect",
            r#"<p>text</p><meta http-equiv="refresh" content="0;url={site}/a">"#,
        ),
        (
            "a preconnect link",
            r#"<p>text</p><LINK rel="preconnect" href="{site}">"#,
        ),
    ];

    async fn stays_offline(app: &AppHandle, folder: &Path, page: &str) -> Result<(), String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        let port = listener
            .local_addr()
            .map_err(|error| error.to_string())?
            .port();
        let reached = Arc::new(AtomicBool::new(false));
        let seen = reached.clone();
        // Each connection is closed at once, so a page that leaks does not wait for an answer.
        std::thread::spawn(move || {
            while listener.accept().is_ok() {
                seen.store(true, Ordering::SeqCst);
            }
        });
        let page = page.replace("{site}", &format!("http://127.0.0.1:{port}"));
        let path = folder.join("offline.pdf");
        let written = write_pdf(app, &path, &page).await;
        tokio::time::sleep(LEAK_WAIT).await;
        if reached.load(Ordering::SeqCst) {
            return Err("the page reached the network".to_owned());
        }
        written?;
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let _ = std::fs::remove_file(&path);
        if bytes.starts_with(b"%PDF-") {
            Ok(())
        } else {
            Err("no PDF was written".to_owned())
        }
    }
}
