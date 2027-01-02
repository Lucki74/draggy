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
    let mut arguments =
        std::env::args()
            .skip(1)
            .flat_map(|argument| match argument.split_once('=') {
                Some((option, value)) if option.starts_with("--") => {
                    vec![option.into(), value.into()]
                }
                _ => vec![argument],
            });
    let is_this = |name: String| "pdf_export".contains(&name);
    let (mut names, mut is_skipped) = (Vec::new(), false);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--list" => is_skipped = true,
            "--skip" => is_skipped |= arguments.next().is_some_and(is_this),
            "--color" | "--format" | "--logfile" | "--shuffle-seed" | "--test-threads" | "-Z" => {
                arguments.next();
            }
            option if option.starts_with('-') => {}
            _ => names.push(argument),
        }
    }
    if is_skipped || !(names.is_empty() || names.into_iter().any(is_this)) {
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
            #[cfg(target_os = "linux")]
            if linux::DIFFERENT.contains(&name) {
                continue;
            }
            if let Err(why) = prints_in_pages(app, folder, &page, &expected).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        #[cfg(target_os = "macos")]
        for (name, page, reason) in REFUSED {
            match write_pdf(app, &folder.join("refused.pdf"), page).await {
                Err(why) if why.contains(reason) => {}
                other => failures.push(format!("{name}: {other:?}")),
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
        if let Err(why) = linux::gtk_settings_come_back(app, folder).await {
            failures.push(format!("GTK's settings: {why}"));
        }
        #[cfg(target_os = "linux")]
        for (name, page, wanted) in linux::KEPT {
            if let Err(why) = linux::keeps(app, folder, page, wanted).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        #[cfg(target_os = "linux")]
        if let Err(why) = linux::recent_files_stay_as_they_are(app, folder).await {
            failures.push(format!("the desktop's recent files: {why}"));
        }
        #[cfg(target_os = "linux")]
        if let Err(why) = linux::a_lost_page_is_an_error(app, folder).await {
            failures.push(format!("a page whose process ends: {why}"));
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
        match pages_in(&bytes) {
            0 => Err("no page was written".to_owned()),
            _ => Ok(()),
        }
    }

    /// The file without its spaces, which are not the same in every writer.
    fn squeezed(bytes: &[u8]) -> String {
        String::from_utf8_lossy(bytes).split_whitespace().collect()
    }

    fn pages_in(bytes: &[u8]) -> usize {
        squeezed(bytes).matches("/Type/Page/").count()
    }

    /// The size of a page as the file says it. GTK rounds it to whole points.
    #[cfg(target_os = "macos")]
    const A4: &str = "/MediaBox[00595.44841.68]";
    #[cfg(target_os = "linux")]
    const A4: &str = "/MediaBox[00595842]";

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
        let paragraphs = each(&format!("<p>Line#. {}</p>", "word ".repeat(60)), 30);
        let mut cases = vec![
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
                "page breaks, also at the end of a box and of the page",
                "<style>i{display:block;page-break-after:always}</style><div>One.<i></i></div><div>Two.<i></i></div><h1 style=\"break-before:page\">Three.</h1><i></i>"
                    .to_owned(),
                expect(3..=3, vec!["One.---Page2---Two.---Page3---Three.".to_owned()]),
            ),
            (
                "page breaks between boxes stacked by a flex layout",
                "<!doctype html><html><head><style>body{display:flex;flex-direction:column;align-items:center}section{break-after:page}</style></head><body><section>One.</section><section>Two.</section></body></html>"
                    .to_owned(),
                expect(2..=2, vec!["One.---Page2---Two.".to_owned()]),
            ),
            (
                "a page break after a heading",
                "<p>Company.</p><h1 style=\"break-after:page\">Title.</h1><p>Body.</p>".to_owned(),
                expect(2..=2, vec!["Company.Title.---Page2---Body.".to_owned()]),
            ),
            (
                "a page break in a hidden box",
                "<div>One.<p style=\"display:none;page-break-after:always\">x</p></div><p>Two.</p>".to_owned(),
                expect(1..=1, vec!["One.Two.".to_owned()]),
            ),
            (
                "a margin that reaches over the foot of the page",
                "<div style=\"height:960px\">One.</div><p style=\"margin:0 0 20px;line-height:20px\">Two.</p>"
                    .to_owned(),
                expect(1..=1, vec!["One.Two.".to_owned()]),
            ),
            (
                "a heading above a table that moves on",
                format!(
                    "<div style=\"height:900px\"></div><h2>Head.</h2><table>{}</table>",
                    each("<tr><td>Row#.</td></tr>", 10).concat()
                ),
                expect(2..=2, vec!["---Page2---Head.Row1.".to_owned()]),
            ),
            (
                "a heading across all columns",
                format!(
                    "<style>h2{{column-span:all}}</style>{}<h2>Span.</h2>",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Span.".to_owned()]].concat()),
            ),
            (
                // Each across both columns, they need more height than one after another in the first.
                "headings across the page's own columns",
                format!(
                    "<style>h2{{column-span:all}}p{{height:200px;margin:0}}</style><div style=\"columns:2\">{}</div><div style=\"height:280px;break-inside:avoid\">End.</div>",
                    each("<h2>Head#.</h2><p>Left#.</p><p>Right#.</p>", 3).concat()
                ),
                expect(2..=2, vec!["Right3.---Page2---End.".to_owned()]),
            ),
            (
                "columns of the page's own that need several sheets",
                format!(
                    "<style>p{{height:400px;margin:0;break-inside:avoid}}</style><div style=\"columns:2\">{}</div>",
                    each("<p>Item#.</p>", 6).concat()
                ),
                expect(
                    3..=3,
                    vec!["Item1.Item2.---Page2---Item3.Item4.---Page3---Item5.Item6.".to_owned()],
                ),
            ),
            (
                "text that a style adds at the end",
                "<style>body::after{content:'Tail.';display:block}</style><div style=\"height:980px\">Top.</div>"
                    .to_owned(),
                expect(2..=2, vec!["Top.---Page2---Tail.".to_owned()]),
            ),
            (
                "empty space that reaches over the foot of the page",
                "<div style=\"height:900px\">One.</div><div style=\"padding:20px 0 60px;line-height:20px\">Two.</div>"
                    .to_owned(),
                expect(1..=1, vec!["One.Two.".to_owned()]),
            ),
            (
                // Small enough to fit without a cut, all would fit on one page.
                "a long address in a table",
                format!(
                    "{}<table><tr><td>One.</td><td>https://example.com/{}</td></tr></table>",
                    paragraphs.concat(),
                    "a1".repeat(200)
                ),
                expect(3..=5, [each("Line#.", 30), vec!["One.".to_owned()]].concat()),
            ),
            (
                "a bar that the page cuts off at the side",
                format!(
                    "<style>body{{overflow-x:hidden}}</style><div style=\"width:400vw;height:4px;background:teal\"></div>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                // Any narrower, the sheets get shorter too and the last line moves on.
                "a sheet with a width of its own on a page that cuts off its sides",
                "<style>body{margin:0;overflow-x:hidden}</style><div style=\"width:210mm;height:1100px;box-sizing:border-box;padding:18mm;border:1px solid\">One.</div>Two."
                    .to_owned(),
                expect(1..=1, vec!["One.Two.".to_owned()]),
            ),
            (
                "a link for screen readers on a page from right to left",
                "<style>html{direction:rtl}</style><a style=\"position:absolute;right:-9999px\">Text</a><p>Text</p>"
                    .to_owned(),
                expect(1..=1, vec!["Text".to_owned()]),
            ),
            (
                // Left of the second sheet it must not show up on the first one too.
                "a box that sticks out at the left",
                format!(
                    "{}<div style=\"position:relative\"><div style=\"position:absolute;top:60px;left:-350px;width:500px\">Side.</div></div>{}",
                    paragraphs[..10].concat(),
                    paragraphs[10..].concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Side.".to_owned()]].concat()),
            ),
            (
                "a margin at the foot of a page with a gradient",
                "<style>html{background:#eef linear-gradient(white,silver)}body{margin:0;background:white}</style><div style=\"height:960px\">One.</div><p style=\"margin:0 0 60px;line-height:20px\">Two.</p>"
                    .to_owned(),
                expect(1..=1, vec!["One.Two.".to_owned()]),
            ),
            (
                "a heading across the columns of a box that has none",
                format!(
                    "{}<span style=\"columns:2\"><h2 style=\"column-span:all\">Span.</h2></span>{}",
                    paragraphs[..15].concat(),
                    paragraphs[15..].concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Span.".to_owned()]].concat()),
            ),
            (
                // If the box in the middle lost its height, all would fit on one page.
                "a chart that fills the rest of the window",
                "<style>body{margin:20px}main{height:100vh;display:flex;flex-direction:column}div{flex:1}hr{height:100%}</style><main><h1>Title.</h1><div><hr></div><p>Legend.</p></main>".to_owned(),
                expect(2..=2, vec!["Title.---Page2---Legend.".to_owned()]),
            ),
            (
                "a footer below a page with a side bar",
                format!(
                    "<style>body{{display:flex;flex-direction:column;min-height:100vh}}main{{flex:1}}aside{{height:100%}}</style><main><aside>Side.</aside>{}<p>Tail.</p></main><footer>Foot.</footer>",
                    paragraphs.concat()
                ),
                expect(3..=5, vec!["Tail.Foot.".to_owned()]),
            ),
            (
                // Kept as high as with the gap before the break, the main part would push the footer to a fourth sheet.
                "a page break beside a side bar",
                format!(
                    "<style>main{{display:grid}}section{{display:flex}}section>div{{flex:1}}div>div{{display:flex;flex-direction:column}}aside{{height:100%}}h2{{break-before:page}}footer{{height:550px;break-inside:avoid}}</style><p>Top.</p><h2>Start.</h2><main><section><div><div><p>One.</p><h2>Two.</h2></div><ul>{}</ul></div><aside>Side.</aside></section></main><footer>Next.</footer>",
                    each("<li>Item#.</li>", 8).concat()
                ),
                expect(3..=3, vec!["Next.".to_owned()]),
            ),
            (
                "a cover page that is higher than a sheet",
                "<style>main{height:120vh;display:flex;flex-direction:column;justify-content:space-between}</style><main><h1>Title.</h1><p>Author.</p></main><p>Text.</p>".to_owned(),
                expect(2..=2, vec!["Title.---Page2---Author.Text.".to_owned()]),
            ),
            (
                // Measured from a wrapper without a box of its own, the text after it would start on a new sheet.
                "a stack with a wrapper that has no box",
                format!(
                    "{}<section style=\"display:flex;flex-direction:column\"><div style=\"display:contents\"><p>In.</p></div>{}</section>",
                    paragraphs[..8].concat(),
                    each("<p>After#.</p>", 40).concat()
                ),
                expect(3..=3, vec!["In.After1.".to_owned()]),
            ),
            (
                // The chart moves on to the second sheet, and must take what follows along.
                "a chart in a column with a height of its own",
                "<style>main{height:1500px;display:flex;flex-direction:column}div{flex:1}hr{height:100%}</style><main><h1>Title.</h1><div><hr></div><p>Legend.</p></main><p>Next.</p>".to_owned(),
                expect(3..=3, vec!["Legend.Next.".to_owned()]),
            ),
            (
                // A line cut in two at the edge of a sheet would be there twice.
                "paragraphs stacked by a flex layout",
                format!(
                    "<style>body{{display:flex;flex-direction:column}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                // With the margins of the two overlapping, both would fit on one page.
                "boxes with margins, stacked by a flex layout",
                "<style>body{display:flex;flex-direction:column}div{margin:400px 0}</style><div>One.</div><div>Two.</div><h2 style=\"break-before:page\">Three.</h2>"
                    .to_owned(),
                expect(3..=3, vec!["One.---Page2---Two.---Page3---Three.".to_owned()]),
            ),
            (
                // Without the margins of the headings all five fit on one page.
                "cards stacked by a flex layout",
                format!(
                    "<style>body{{display:flex;flex-direction:column}}h2{{height:100px;margin:70px 0}}h3{{break-before:page}}</style>{}<h3>End.</h3>",
                    each("<section><h2>Card#.</h2></section>", 5).concat()
                ),
                expect(
                    3..=3,
                    vec!["Card4.---Page2---Card5.---Page3---End.".to_owned()],
                ),
            ),
            (
                "centred boxes with margins at their sides",
                format!(
                    "<style>body{{display:flex;flex-direction:column;align-items:center}}</style><section style=\"margin:0 250px;break-after:page\">One. {}</section><section>Two.</section>",
                    "word ".repeat(300)
                ),
                expect(3..=3, vec!["One.".to_owned(), "---Page3---Two.".to_owned()]),
            ),
            (
                "boxes stacked by a flex layout, far apart",
                "<style>body{display:flex;flex-direction:column;gap:600px}</style><div>One.</div><div>Two.</div><div>Three.</div><h2 style=\"break-before:page\">Four.</h2>"
                    .to_owned(),
                expect(3..=3, vec!["Two.---Page2---Three.---Page3---Four.".to_owned()]),
            ),
            (
                "a heading above a hidden box",
                format!(
                    "<div style=\"height:905px\"></div><h2>Head.</h2><div style=\"display:none\">x</div><p>Body. {}</p>",
                    "word ".repeat(120)
                ),
                expect(2..=2, vec!["---Page2---Head.Body.".to_owned()]),
            ),
            (
                "sections that are laid out only when seen",
                each(
                    &format!("<section style=\"content-visibility:auto\">Line#. {}</section>", "word ".repeat(60)),
                    30,
                )
                .concat(),
                expect(2..=5, each("Line#.", 30)),
            ),
            (
                "headings in a row",
                "<div style=\"height:890px\"></div><h1>Big.</h1><h2>Small.</h2><p>Text.</p>".to_owned(),
                expect(2..=2, vec!["---Page2---Big.Small.Text.".to_owned()]),
            ),
            (
                "styles for paper",
                "<style>@media screen{p{display:none}}@media print{b{display:none}}</style><p>Paper.</p><b>Screen.</b>"
                    .to_owned(),
                expect(1..=1, vec!["Paper.".to_owned()]),
            ),
            (
                "a box far down the page",
                "<p>Top.</p><div style=\"position:absolute;top:3000px\">Deep.</div>".to_owned(),
                expect(4..=4, vec!["Top.".to_owned(), "Deep.".to_owned()]),
            ),
            (
                "a box far down an old page",
                "<html><body><p>Top.</p><div style=\"position:absolute;top:3000px\">Deep.</div></body></html>"
                    .to_owned(),
                expect(4..=4, vec!["Top.".to_owned(), "Deep.".to_owned()]),
            ),
            (
                "a header fixed to the window",
                format!(
                    "<style>header{{position:fixed;top:0}}main{{position:relative}}</style><header>Head.</header><main>{}</main>",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Head.".to_owned()]].concat()),
            ),
            (
                "a header that sticks to the window",
                format!(
                    "<style>header{{position:sticky;top:0;background:white}}p{{position:relative}}</style><header>Head.</header>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Head.".to_owned()]].concat()),
            ),
            (
                "text with depth",
                format!(
                    "<style>p{{transform:translateZ(0)}}p+p{{transform:none;rotate:x 0deg}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "text that fades in",
                format!(
                    "<style>@keyframes show{{to{{opacity:1}}}}p{{opacity:0;animation:show 1s 1s forwards}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "a page that scrolls inside a box",
                format!(
                    "<style>div{{height:100vh;display:flex;overflow:hidden}}main{{flex:1;display:flex;flex-direction:column;overflow:auto}}</style><div><nav>Menu.</nav><main>{}</main></div>",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Menu.".to_owned()]].concat()),
            ),
            (
                "a page break in a box that has nothing to scroll",
                "<style>div{height:100vh;overflow:hidden}main{height:100%;overflow:auto}h2{break-before:page}</style><div><main><p>One.</p><h2>Two.</h2></main></div>".to_owned(),
                expect(2..=2, vec!["One.---Page2---Two.".to_owned()]),
            ),
            (
                // Let out at the side, the row would be too wide for any sheet.
                "a page break in a box that cuts off a wide row",
                format!(
                    "<style>main{{overflow-x:hidden}}div{{width:2400px}}h2{{break-before:page}}</style><main><div>One.</div>{}<h2>Two.</h2></main>",
                    paragraphs[..8].concat()
                ),
                expect(2..=2, vec!["One.".to_owned(), "---Page2---Two.".to_owned()]),
            ),
            (
                // The table is too wide for the box, but not for a sheet that is scaled down.
                "a wide table in a page that scrolls only downwards",
                format!(
                    "<style>div{{height:100vh;display:flex}}nav{{width:180px}}main{{flex:1;overflow-x:hidden;overflow-y:auto}}td{{min-width:100px}}</style><div><nav>Menu.</nav><main><table><tr>{}</tr></table>{}</main></div>",
                    each("<td>Cell#.</td>", 8).concat(),
                    paragraphs.concat()
                ),
                expect(2..=5, [each("Cell#.", 8), each("Line#.", 30)].concat()),
            ),
            (
                "a page that scrolls in a row of a grid",
                format!(
                    "<style>body{{margin:0;display:grid;grid-template-rows:50px calc(100vh - 90px) 40px}}main{{overflow-x:hidden;overflow-y:auto}}</style><header>Head.</header><main>{}</main><footer>Foot.</footer>",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Foot.".to_owned()]].concat()),
            ),
            (
                "a page break in a row of a grid",
                "<style>body{margin:0;display:grid;grid-template-rows:50px calc(100vh - 50px)}main{overflow:auto}h2{break-before:page}</style><header>Head.</header><main><p>One.</p><h2>Two.</h2></main>".to_owned(),
                expect(2..=2, vec!["One.---Page2---Two.".to_owned()]),
            ),
            (
                "a page that scrolls beside a bar placed from the last row",
                format!(
                    "<style>body{{margin:0;height:100vh;display:grid;grid-template:56px 1fr/64px 1fr}}aside{{grid-row:1/-1}}main{{overflow:auto}}</style><aside>Bar.</aside><header>Head.</header><main>{}</main>",
                    paragraphs[..12].concat()
                ),
                expect(2..=2, each("Line#.", 12)),
            ),
            (
                "a box that scrolls beside a bar placed from the last row",
                format!(
                    "<style>div{{margin:0;height:100vh;display:grid;grid-template:56px 1fr/64px 1fr}}aside{{grid-row:1/-1}}main{{overflow:auto}}</style><div><aside>Bar.</aside><header>Head.</header><main>{}</main></div>",
                    paragraphs[..12].concat()
                ),
                expect(2..=2, each("Line#.", 12)),
            ),
            (
                "a page that scrolls inside a box with a message waiting below it",
                format!(
                    "<style>div{{position:relative;height:100vh;display:flex;flex-direction:column;overflow:hidden}}main{{flex:1 1 0;overflow:auto}}aside{{position:absolute;bottom:-60px}}</style><div><main>{}</main><aside>Saved</aside></div>",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                // It stays cut off as on a screen, and so does not cover what follows.
                "a list that scrolls inside a panel",
                format!(
                    "<style>section{{height:300px;display:flex;flex-direction:column}}ul{{flex:1;overflow:auto}}</style><section><ul>{}</ul></section><p>Next.</p>",
                    each("<li>Item#.</li>", 80).concat()
                ),
                expect(1..=1, vec!["Item1.".to_owned(), "Next.".to_owned()]),
            ),
            (
                // As on a screen, only its left part is there.
                "a table wider than three sheets in a box that scrolls",
                format!(
                    "<div style=\"overflow-x:auto\"><table style=\"min-width:2400px\"><tr><td>Left.</td><td>Right.</td></tr></table></div>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, [each("Line#.", 30), vec!["Left.".to_owned()]].concat()),
            ),
            (
                "text that appears as the page scrolls",
                format!(
                    "<style>@keyframes show{{to{{opacity:1}}}}p{{opacity:0;animation:show linear forwards;animation-timeline:view()}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                // Where WebKit cannot tie it to scrolling, as on macOS 15, it would hide the text on a screen too.
                "text that leaves as the page scrolls",
                format!(
                    "<style>@keyframes hide{{to{{opacity:0}}}}@supports(animation-timeline:view()){{p{{animation:hide linear forwards;animation-timeline:view();animation-range:exit}}}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "text that grows as the page scrolls",
                format!(
                    "<style>@keyframes grow{{to{{transform:none}}}}p{{transform:scale(0);animation:grow linear forwards;animation-timeline:view()}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "text that slides in as the page scrolls",
                format!(
                    "<style>@keyframes slide{{to{{transform:none}}}}p{{transform:translateX(-100%);animation:slide linear forwards;animation-timeline:view()}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "text with two effects as the page scrolls",
                format!(
                    "<style>@keyframes show{{to{{opacity:1}}}}@keyframes grow{{to{{transform:none}}}}p{{opacity:0;transform:scale(0);animation:show linear forwards,grow linear forwards;animation-timeline:view(),view()}}</style>{}",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "a wide table that scrolls sideways on a centred page",
                format!(
                    "<style>body{{max-width:600px;margin:0 auto}}div{{overflow-x:auto}}td{{min-width:100px}}</style><div><table><tr>{}</tr></table></div>",
                    each("<td>Cell#.</td>", 9).concat()
                ),
                expect(1..=1, each("Cell#.", 9)),
            ),
            (
                "a long line of code that scrolls sideways",
                format!("<pre style=\"overflow-x:auto\">{}End.</pre>", "word ".repeat(60)),
                expect(1..=1, vec!["End.".to_owned()]),
            ),
            (
                "a dialog that scrolls over the page",
                format!(
                    "<style>main{{position:fixed;inset:0;display:flex;align-items:center}}section{{max-height:90vh;display:flex;flex-direction:column}}div{{overflow:auto}}</style><main><section><h1>Title.</h1><div>{}</div></section></main>",
                    paragraphs.concat()
                ),
                expect(3..=5, [vec!["Title.".to_owned()], each("Line#.", 30)].concat()),
            ),
            (
                // With room for it the page would get wider, and its text smaller on fewer sheets. A scroll bar that
                // takes some of the window must not make it look like a part of the page.
                "a closed menu beside the window",
                format!(
                    "<style>::-webkit-scrollbar{{width:17px}}</style><nav style=\"position:fixed;top:0;bottom:0;right:-300px;width:300px;overflow:auto\">{}</nav>{}",
                    each("<p>Link#.</p>", 60).concat(),
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                "a float in a box that could scroll",
                "<div style=\"overflow:auto\"><div style=\"float:left\">Left.</div></div><p>Next.</p>".to_owned(),
                expect(1..=1, vec!["Left.".to_owned(), "Next.".to_owned()]),
            ),
            (
                "a heading indented far off a page from right to left",
                format!(
                    "<html dir=\"rtl\"><body><h1 style=\"text-indent:-99999px\">Away.</h1><main dir=\"ltr\">{}</main></body></html>",
                    paragraphs.concat()
                ),
                expect(3..=5, each("Line#.", 30)),
            ),
            (
                // Any narrower than they are drawn, each takes two lines and they need another page.
                "boxes stacked by a flex layout on a page with a zoom",
                format!(
                    "<style>body{{zoom:.8}}main{{display:flex;flex-direction:column;align-items:center}}h2{{break-before:page}}</style><main>{}<h2>End.</h2></main>",
                    each("<div>A short line of text, number #.</div>", 45).concat()
                ),
                expect(2..=2, vec!["number45.---Page2---End.".to_owned()]),
            ),
            (
                "forms named like parts of the page",
                format!(
                    "{}<div><form style=\"break-after:page\"><input name=\"parentNode\"><input name=\"style\">Form.</form></div>{}",
                    ["documentElement", "querySelector", "createElement"]
                        .map(|name| format!("<form name=\"{name}\"></form>"))
                        .concat(),
                    paragraphs.concat()
                ),
                expect(4..=6, each("Line#.", 30)),
            ),
            (
                "a picture wider than the paper",
                "<p>Before.</p><img width=\"4000\" height=\"4000\" src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4000' height='4000'/>\"><div style=\"height:300px\"></div><p>After.</p>"
                    .to_owned(),
                // At full width the picture is as high as it is wide. Shrunk with the page, all would fit on one.
                expect(2..=2, vec!["Before.".to_owned(), "After.".to_owned()]),
            ),
            (
                "a caption placed on a picture wider than the paper",
                "<!doctype html><html><body><figure style=\"position:relative;display:inline-block\"><img width=\"4000\" height=\"1000\" src=\"data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='4000' height='1000'/>\"><figcaption style=\"position:absolute;right:20px\">Caption.</figcaption></figure></body></html>"
                    .to_owned(),
                expect(1..=1, vec!["Caption.".to_owned()]),
            ),
            (
                "text far off the screen",
                format!(
                    "<!doctype html><html dir=\"rtl\"><body>{}<div style=\"position:absolute;left:-9999px\">Away.</div></body></html>",
                    paragraphs.concat()
                ),
                expect(3..=5, Vec::new()),
            ),
            (
                "a link within the page",
                "<p><a href=\"#end\">Go.</a></p><p id=\"end\">End.</p>".to_owned(),
                expect(1..=1, vec!["Go.End.".to_owned()]),
            ),
            (
                "an empty document",
                String::new(),
                expect(1..=1, Vec::new()),
            ),
        ];
        // Each of these on the page itself keeps text out of the columns.
        for style in [
            "display:flex",
            "display:none",
            "zoom:1.5",
            "writing-mode:vertical-rl",
            "position:absolute;left:300px",
            "transform:rotate(90deg)",
            "contain:strict;height:100vh",
            "display:flex!important;height:50px!important",
        ] {
            let text = paragraphs.concat();
            cases.push((
                style,
                format!("<html style=\"{style}\"><body>{text}</body></html>"),
                expect(3..=5, each("Line#.", 30)),
            ));
        }
        cases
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
        let (raw, pages) = (squeezed(&bytes), pages_in(&bytes));
        if !expected.pages.contains(&pages) {
            return Err(format!("{pages} pages"));
        }
        if !raw.contains(&format!("({pages}/{pages})")) {
            return Err("the last page has no number".to_owned());
        }
        if raw.matches(A4).count() != pages {
            return Err("not every page is A4".to_owned());
        }
        // A link within the page leads nowhere yet, and must not lead to some other part of the file.
        if raw
            .split("/Dest")
            .skip(1)
            .any(|target| !target.starts_with("null"))
        {
            return Err("a link leads to something that is not there".to_owned());
        }
        if expected.text.is_empty() {
            return Ok(());
        }
        // Without the number at the foot of each page.
        let feet: Vec<String> = (1..=pages)
            .map(|number| format!("{number}/{pages}"))
            .collect();
        let printed: String = read_pdf(&bytes)
            .map_err(|error| error.to_string())?
            .lines()
            .map(|line| line.split_whitespace().collect::<String>())
            .filter(|line| !feet.contains(line))
            .collect();
        for text in &expected.text {
            let count = printed.matches(text).count();
            if count != 1 {
                return Err(format!("{text} is there {count} times"));
            }
        }
        Ok(())
    }

    /// Pages that would lose something on paper, and what the reason must say.
    #[cfg(target_os = "macos")]
    const REFUSED: [(&str, &str, &str); 4] = [
        (
            "a page without end",
            "<div style=\"height:30000000px\">text</div>",
            "At most 2000",
        ),
        (
            "a box wider than three sheets",
            "<div style=\"width:2100px;text-align:right\">text</div>",
            "three times as wide",
        ),
        (
            "a bar of forty sheets that the page cuts off",
            "<style>body{overflow-x:hidden}</style><p>One.</p><div style=\"width:30000px;height:4px;background:teal\"></div>",
            "three times as wide",
        ),
        (
            "a box placed four sheets to the right",
            "<p>One.</p><div style=\"position:absolute;left:400vw\">Two.</div>",
            "three times as wide",
        ),
    ];

    #[cfg(target_os = "linux")]
    mod linux {
        use draggy_documents::office_pdf::read_pdf;
        use gtk::prelude::{GtkSettingsExt as _, RecentManagerExt as _};
        use tauri::Manager as _;
        use webkit2gtk::WebViewExt as _;

        use super::*;

        /// WebKitGTK cuts the pages itself, and these come out with breaks in other places or without what sticks out.
        pub const DIFFERENT: [&str; 23] = [
            "a long document",
            "page breaks between boxes stacked by a flex layout",
            "a margin that reaches over the foot of the page",
            "columns of the page's own that need several sheets",
            "empty space that reaches over the foot of the page",
            "a bar that the page cuts off at the side",
            "a box that sticks out at the left",
            "a margin at the foot of a page with a gradient",
            "a chart that fills the rest of the window",
            "a page break beside a side bar",
            "a chart in a column with a height of its own",
            "boxes with margins, stacked by a flex layout",
            "cards stacked by a flex layout",
            "centred boxes with margins at their sides",
            "headings in a row",
            "a page break in a box that has nothing to scroll",
            "a page break in a row of a grid",
            "boxes stacked by a flex layout on a page with a zoom",
            "text far off the screen",
            "zoom:1.5",
            "writing-mode:vertical-rl",
            "position:absolute;left:300px",
            "transform:rotate(90deg)",
        ];

        pub async fn every_page_is_printed(app: &AppHandle, folder: &Path) -> Result<(), String> {
            let mut content =
                "# Quarterly report\n\nПривет, café.\n\nThe first office files it.\n".to_owned();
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
                // Joined letters would lose their text.
                "The first office files it.",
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

        /// Pages, and a text in each that must be on paper.
        pub const KEPT: [(&str, &str, &str); 2] = [
            (
                "text for a browser without scripts",
                "<html><body><p>text</p><noscript><p>Without scripts.</p></noscript></body></html>",
                "Without scripts.",
            ),
            (
                "a wide table on a page that names a form like a part of the document",
                "<html><body><form name=images></form><form name=querySelectorAll></form><table><tr>\
                 <td style='min-width:1600px'>first</td><td>Rightmost</td></tr></table></body></html>",
                "Rightmost",
            ),
        ];

        pub async fn keeps(
            app: &AppHandle,
            folder: &Path,
            page: &str,
            wanted: &str,
        ) -> Result<(), String> {
            let path = folder.join("kept.pdf");
            write_pdf(app, &path, page).await?;
            let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
            let text = read_pdf(&bytes).map_err(|error| error.to_string())?;
            match text.contains(wanted) {
                true => Ok(()),
                false => Err(format!("{wanted:?} is missing from:\n{text}")),
            }
        }

        /// WebKit lays a page out in a process of its own. Printing one whose process had ended took the app with it.
        pub async fn a_lost_page_is_an_error(app: &AppHandle, folder: &Path) -> Result<(), String> {
            let path = folder.join("lost.pdf");
            let export = {
                let (app, path) = (app.clone(), path.clone());
                tauri::async_runtime::spawn(async move { write_pdf(&app, &path, "# Title").await })
            };
            while !export.inner().is_finished() {
                for (label, window) in app.webview_windows() {
                    if label.starts_with("pdf-writer") {
                        let _ = window
                            .with_webview(|platform| platform.inner().terminate_web_process());
                    }
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            match export.await.map_err(|error| error.to_string())? {
                Err(why) if why.contains("WebKit stopped") => {}
                other => return Err(format!("{other:?}")),
            }
            write_pdf(app, &path, "# Title").await
        }

        /// GTK lists what it printed, and that file is gone once the export is written.
        pub async fn recent_files_stay_as_they_are(
            app: &AppHandle,
            folder: &Path,
        ) -> Result<(), String> {
            write_pdf(app, &folder.join("recent.pdf"), "# Title").await?;
            tokio::time::sleep(Duration::from_secs(1)).await;
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.run_on_main_thread(move || {
                let items = gtk::RecentManager::default().map(|manager| manager.items());
                let _ = tx.send(items.map_or(0, |items| items.len()));
            })
            .map_err(|error| error.to_string())?;
            match rx.await.map_err(|error| error.to_string())? {
                0 => Ok(()),
                count => Err(format!("{count} were added")),
            }
        }

        /// They are the whole app's, so exports that overlap must not leave their own values in them.
        pub async fn gtk_settings_come_back(app: &AppHandle, folder: &Path) -> Result<(), String> {
            let before = settings(app, Some("file,draggy-test")).await?;
            exports_at_once(app, folder).await?;
            match settings(app, None).await? {
                after if after == before => Ok(()),
                after => Err(format!("they were {before:?} and are {after:?}")),
            }
        }

        /// Sets the print backends if `backends` is given, and answers what they and the hinting are then.
        async fn settings(
            app: &AppHandle,
            backends: Option<&'static str>,
        ) -> Result<(Option<String>, i32), String> {
            let (tx, rx) = tokio::sync::oneshot::channel();
            app.run_on_main_thread(move || {
                let Some(settings) = gtk::Settings::default() else {
                    return;
                };
                if backends.is_some() {
                    settings.set_gtk_print_backends(backends);
                }
                let now = settings.gtk_print_backends().map(Into::into);
                let _ = tx.send((now, settings.gtk_xft_hinting()));
            })
            .map_err(|error| error.to_string())?;
            rx.await.map_err(|error| error.to_string())
        }
    }
}
