//! Exports PDFs through the app's real hidden window on macOS, where WebKit loads and prints them. WebKit needs the
//! main thread, which the test harness keeps for itself, so this target has its own `main`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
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
    // SAFETY: nothing else runs yet. It keeps the web view's storage out of the real Library folder.
    unsafe { std::env::set_var("CFFIXED_USER_HOME", home.path()) };
    let mut context = draggy_win::context();
    context.config_mut().app.windows.clear();
    let mut app = tauri::Builder::default()
        .build(context)
        .expect("the app builds");
    // Set before the app starts, which would otherwise take the focus from whoever is working.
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

#[cfg(target_os = "macos")]
mod export {
    use std::net::TcpListener;
    use std::ops::RangeInclusive;
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use draggy_documents::office_pdf::read_pdf;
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
        for (name, page, expected) in paged() {
            if let Err(why) = prints_in_pages(app, folder, &page, &expected).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        if let Err(why) = a_page_without_end_is_refused(app, folder).await {
            failures.push(format!("a page without end: {why}"));
        }
        if let Err(why) = exports_back_to_back(app, folder).await {
            failures.push(format!("exports back to back: {why}"));
        }
        if let Err(why) = exports_at_once(app, folder).await {
            failures.push(format!("exports at once: {why}"));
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
        // An export that misses the end of its window waits five seconds for it, which is a minute for all of them.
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
    /// How many pages a document must fill, and text that must be on them once, spaces aside.
    struct Expected {
        pages: RangeInclusive<usize>,
        text: Vec<String>,
    }

    fn paged() -> Vec<(&'static str, String, Expected)> {
        let each = |text: &str, count: usize| -> Vec<String> {
            (1..=count)
                .map(|index| text.replace('#', &index.to_string()))
                .collect()
        };
        let cells = |name: &str| each(&format!("<td>{name}#.</td>"), 30).concat();
        let table = format!(
            "<table><tr>{}</tr><tr>{}</tr></table>",
            cells("Column"),
            cells("Value")
        );
        let wide = "<div style=\"width:1800px;text-align:right\">Edge.</div>";
        let expect = |pages, text| Expected { pages, text };
        vec![
            (
                // Each heading must be followed by its own text, not by the end of the page.
                "a long document",
                each(
                    &format!("<h2>Section#.</h2><p>Start#. {}</p>", "word ".repeat(120)),
                    60,
                )
                .concat(),
                expect(10..=25, each("Section#.Start#.", 60)),
            ),
            (
                "a table wider than the paper",
                table,
                expect(1..=2, [each("Column#.", 30), each("Value#.", 30)].concat()),
            ),
            (
                "a box wider than the paper",
                wide.to_owned(),
                expect(1..=1, vec!["Edge.".to_owned()]),
            ),
            (
                // Printing this one with WebKit's own print call ended the app.
                "a box wider than the paper, right to left",
                format!("<html dir=\"rtl\"><body>{wide}</body></html>"),
                expect(1..=1, vec!["Edge".to_owned()]),
            ),
            (
                "a word longer than a line",
                format!("<p>{}End.</p>", "x".repeat(400)),
                expect(1..=1, vec!["End.".to_owned()]),
            ),
            (
                "a box as high as the screen",
                "<html><body style=\"margin:0\"><div style=\"height:100vh\">One.</div>Two.</body></html>"
                    .to_owned(),
                expect(2..=2, vec!["One.---Page2---Two.".to_owned()]),
            ),
            (
                "an empty document",
                String::new(),
                expect(1..=1, Vec::new()),
            ),
        ]
    }

    async fn prints_in_pages(
        app: &AppHandle,
        folder: &Path,
        page: &str,
        expected: &Expected,
    ) -> Result<(), String> {
        let path = folder.join("paged.pdf");
        write_pdf(app, &path, page).await?;
        let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
        let _ = std::fs::remove_file(&path);
        let raw: String = String::from_utf8_lossy(&bytes).split_whitespace().collect();
        let pages = raw.matches("/Type/Page/").count();
        if !expected.pages.contains(&pages) {
            return Err(format!("{pages} pages"));
        }
        if !raw.contains(&format!("({pages}/{pages})")) {
            return Err("the last page has no number".to_owned());
        }
        if expected.text.is_empty() {
            return Ok(());
        }
        let printed: String = read_pdf(&bytes)
            .map_err(|error| error.to_string())?
            .split_whitespace()
            .collect();
        for text in &expected.text {
            let count = printed.matches(text).count();
            if count != 1 {
                return Err(format!("{text} is there {count} times"));
            }
        }
        Ok(())
    }

    async fn a_page_without_end_is_refused(app: &AppHandle, folder: &Path) -> Result<(), String> {
        let page = "<div style=\"height:30000000px\">text</div>";
        match write_pdf(app, &folder.join("endless.pdf"), page).await {
            Err(why) if why.contains("At most 2000") => Ok(()),
            other => Err(format!("{other:?}")),
        }
    }
}
