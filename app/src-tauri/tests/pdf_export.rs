//! Exports PDFs through the app's real hidden window on macOS and Linux, where WebKit loads and prints them. WebKit
//! needs the main thread, which the test harness keeps for itself, so this target has its own `main`. On Linux it also
//! needs a display, so it runs only when asked: `DRAGGY_PDF_TEST=1 xvfb-run -a cargo test --test pdf_export`.

#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DRAGGY_PDF_TEST").is_none() {
        println!("pdf_export: skipped, DRAGGY_PDF_TEST is not set");
        return;
    }
    // Without the harness nobody else reads the arguments, and these cases take many seconds.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut names = arguments
        .iter()
        .filter(|argument| !argument.starts_with('-') && argument.parse::<u32>().is_err())
        .peekable();
    let is_named = names.peek().is_none() || names.any(|name| "pdf_export".contains(name.as_str()));
    if !is_named || arguments.iter().any(|argument| argument == "--list") {
        println!("pdf_export: skipped, the arguments do not ask for it");
        return;
    }
    // In the target folder, because WebKit's own processes may put a file back after the folder is removed.
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp home");
    // SAFETY: nothing else runs yet. It keeps the web view's storage out of the user's real folders.
    unsafe {
        for name in ["CFFIXED_USER_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            std::env::set_var(name, home.path());
        }
    }
    let mut context = draggy_win::context();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .build(context)
        .expect("the app builds");
    #[cfg(target_os = "macos")]
    let mut app = app;
    // Set before the app starts, which would otherwise take the focus from whoever is working.
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
    // A case that panics or hangs must fail the test, not leave it running.
    let left_behind = home.path().to_owned();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(300));
        eprintln!("FAILED the cases did not finish in time");
        let _ = std::fs::remove_dir_all(left_behind);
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
    app.run(|_app, event| {
        // Closing the last print window would end the app, and the test with it, before the cases have run.
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(not(windows))]
mod export {
    use std::net::TcpListener;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use draggy_win::ipc::pdf_writer::write_pdf;
    use tauri::{AppHandle, Url, WebviewUrl, WebviewWindowBuilder};

    /// How long a leak gets to reach the listener. WebKit asked within a second in every case that leaked.
    const LEAK_WAIT: Duration = Duration::from_millis(1500);

    pub async fn run(app: &AppHandle, folder: &Path) -> Vec<String> {
        let mut failures = Vec::new();
        // The offline cases prove nothing unless a page that may reach the listener does.
        if let Err(why) = an_ordinary_page_is_seen(app).await {
            failures.push(format!("the listener: {why}"));
        }
        for (name, page) in OFFLINE {
            if let Err(why) = stays_offline(app, folder, page).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        if let Err(why) = exports_back_to_back(app, folder).await {
            failures.push(format!("exports back to back: {why}"));
        }
        if let Err(why) = exports_at_once(app, folder).await {
            failures.push(format!("exports at once: {why}"));
        }
        #[cfg(target_os = "linux")]
        if let Err(why) = linux::every_page_is_printed(app, folder).await {
            failures.push(format!("a long document: {why}"));
        }
        #[cfg(target_os = "linux")]
        if let Err(why) = linux::print_backends_come_back(app, folder).await {
            failures.push(format!("GTK's print backends: {why}"));
        }
        failures
    }

    /// Nothing waits between these, so each window opens while the last one is still closing. Before exports waited
    /// for that, one of the first seven failed in every run.
    async fn exports_back_to_back(app: &AppHandle, folder: &Path) -> Result<(), String> {
        let path = folder.join("again.pdf");
        let started = Instant::now();
        for turn in 1..=12 {
            write_pdf(app, &path, "# Title")
                .await
                .map_err(|error| format!("export {turn}: {error}"))?;
        }
        // Five seconds of waiting in each is a minute for all of them. On macOS an export that misses the end of its
        // window waits that long for it, on Linux one that asks a desktop that does not answer for its theme.
        match started.elapsed() {
            took if took < Duration::from_secs(40) => Ok(()),
            took => Err(format!("they took {took:?}")),
        }
    }

    async fn exports_at_once(app: &AppHandle, folder: &Path) -> Result<(), String> {
        let exports: Vec<_> = (1..=6)
            .map(|turn| {
                let (app, path) = (app.clone(), folder.join(format!("at-once-{turn}.pdf")));
                tauri::async_runtime::spawn(async move { write_pdf(&app, &path, "# Title").await })
            })
            .collect();
        for export in exports {
            export.await.map_err(|error| error.to_string())??;
        }
        Ok(())
    }

    /// Listens on a local port and notes any connection. Each is closed at once, so a page that gets through does not
    /// wait for an answer.
    fn listen() -> std::io::Result<(String, Arc<AtomicBool>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let site = format!("http://{}", listener.local_addr()?);
        let reached = Arc::new(AtomicBool::new(false));
        let seen = reached.clone();
        std::thread::spawn(move || {
            while listener.accept().is_ok() {
                seen.store(true, Ordering::SeqCst);
            }
        });
        Ok((site, reached))
    }

    async fn an_ordinary_page_is_seen(app: &AppHandle) -> Result<(), String> {
        let (site, reached) = listen().map_err(|error| error.to_string())?;
        let url = Url::parse(&site).map_err(|error| error.to_string())?;
        // It stays open: a window closing here could take the first print window with it.
        WebviewWindowBuilder::new(app, "ordinary", WebviewUrl::External(url))
            .visible(false)
            .build()
            .map_err(|error| error.to_string())?;
        // The first page of a cold machine also waits for WebKit's own processes to start.
        for _ in 0..300 {
            if reached.load(Ordering::SeqCst) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("an ordinary page did not reach it".to_owned())
    }

    /// Pages that try to reach `{site}` while they are printed.
    const OFFLINE: [(&str, &str); 10] = [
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
        (
            "an embedded PDF",
            r#"<p>text</p><embed type="application/pdf" src="{site}/a.pdf">"#,
        ),
        (
            "a PDF as an object",
            r#"<html><body><OBJECT TYPE="application/pdf" DATA="{site}/a.pdf">text</OBJECT></body></html>"#,
        ),
        (
            "a frameset",
            r#"<html><frameset><frame src="{site}/a"></frameset></html>"#,
        ),
    ];

    async fn stays_offline(app: &AppHandle, folder: &Path, page: &str) -> Result<(), String> {
        let (site, reached) = listen().map_err(|error| error.to_string())?;
        let page = page.replace("{site}", &site);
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

    #[cfg(target_os = "linux")]
    mod linux {
        use draggy_documents::office_pdf::read_pdf;
        use gtk::prelude::GtkSettingsExt as _;

        use super::*;

        pub async fn every_page_is_printed(app: &AppHandle, folder: &Path) -> Result<(), String> {
            let mut content = "# Quarterly report\n\nПривет, café.\n".to_owned();
            for line in 1..=120 {
                content.push_str(&format!("\nParagraph number {line} of the report.\n"));
            }
            let path = folder.join("a name with spaces é.pdf");
            write_pdf(app, &path, &content).await?;
            let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
            let text = read_pdf(&bytes).map_err(|error| error.to_string())?;
            for wanted in [
                "Quarterly report",
                "Привет, café.",
                "Paragraph number 120 of the report.",
                "--- Page 2 ---",
            ] {
                if !text.contains(wanted) {
                    return Err(format!("{wanted:?} is missing from:\n{text}"));
                }
            }
            let pages: Vec<&str> = text.split("--- Page ").skip(1).collect();
            for (index, page) in pages.iter().enumerate() {
                let number = format!("{} / {}", index + 1, pages.len());
                if !page.contains(&number) {
                    return Err(format!("{number:?} is missing from:\n{page}"));
                }
            }
            Ok(())
        }

        /// The setting is the whole app's, so exports that overlap must not leave their own value in it.
        pub async fn print_backends_come_back(
            app: &AppHandle,
            folder: &Path,
        ) -> Result<(), String> {
            let mark = "file,draggy-test";
            backends(app, Some(mark)).await?;
            exports_at_once(app, folder).await?;
            match backends(app, None).await? {
                Some(value) if value == mark => Ok(()),
                other => Err(format!("they were left at {other:?}")),
            }
        }

        /// Sets the print backends if `value` is given, and answers what they are then.
        async fn backends(
            app: &AppHandle,
            value: Option<&'static str>,
        ) -> Result<Option<String>, String> {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.run_on_main_thread(move || {
                let settings = gtk::Settings::default();
                if let (Some(settings), Some(value)) = (&settings, value) {
                    settings.set_gtk_print_backends(Some(value));
                }
                let _ = tx.send(settings.and_then(|settings| settings.gtk_print_backends()));
            })
            .map_err(|error| error.to_string())?;
            rx.await
                .map(|value| value.map(Into::into))
                .map_err(|error| error.to_string())
        }
    }
}
