//! Opens pages of several sites in a real WebKit view, readied as a pane tab is, to see that each page hides what the
//! lists hide on its own site and nothing that they hide on others. WebKit needs the main thread, which the test harness
//! keeps, so this target has its own `main`. On Linux it needs a display: `xvfb-run -a cargo test --test site_hides`.

#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
fn main() {
    let names: Vec<String> = std::env::args().skip(1).collect();
    let asked_for = |name: &String| name.starts_with('-') || "site_hides".contains(name.as_str());
    let no_display = cfg!(target_os = "linux")
        && ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .all(|name| std::env::var_os(name).is_none());
    if no_display || names.iter().any(|name| name == "--list") || !names.iter().all(asked_for) {
        println!("site_hides: skipped, there is no display or the arguments do not ask for it");
        return;
    }
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp home");
    // SAFETY: nothing else runs yet. It keeps the web view's storage out of the real folders.
    unsafe {
        std::env::set_var("CFFIXED_USER_HOME", home.path());
        std::env::set_var("XDG_DATA_HOME", home.path());
    }
    let mut context = draggy_win::context();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .register_uri_scheme_protocol("pages", |_, request| pages::answer(request.uri().path()))
        .build(context)
        .expect("the app builds");
    #[cfg(target_os = "macos")]
    let app = {
        let mut app = app;
        // Set before the app starts, which would otherwise take the focus from whoever is working.
        app.set_activation_policy(tauri::ActivationPolicy::Prohibited);
        app
    };
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let limit = std::time::Duration::from_secs(60);
        let result = tokio::time::timeout(limit, pages::run(&handle)).await;
        let code = match result.unwrap_or_else(|_| Err("not done in time".to_owned())) {
            Ok(()) => 0,
            Err(why) => {
                eprintln!("FAILED {why}");
                1
            }
        };
        println!("site_hides: done");
        drop(home);
        let _ = handle.run_on_main_thread(move || std::process::exit(code));
    });
    app.run(|_app, event| {
        // Without a window the app would end, and the test with it, before the cases have run.
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(not(windows))]
mod pages {
    use std::time::{Duration, Instant};

    use draggy_win::browser::{adblock, content_rules, site_hides};
    use tauri::http::Response;
    use tauri::{AppHandle, Url, Webview, WebviewUrl, WebviewWindowBuilder};

    /// `.seen` is hidden on every site here, which tells that a page has its answer.
    const LIST: &str = "site.test,other.test,frame.test##.seen\n\
        site.test##.broken:is(((\n\
        site.test##.ad\n\
        www.site.test#@#.ad\n\
        frame.test##.framed\n\
        third.test###content\n";

    const PAGE: &str = "<!doctype html><style>#strong.ad { display: block !important }</style>\
        <p class=seen>1</p><p class=ad>2</p><p class=ad id=strong>3</p><p class=framed>4</p><p id=content>5</p>";

    /// What is still to be seen of `PAGE`.
    const LEFT: &str = "[...document.querySelectorAll('p')]\
        .filter((p) => getComputedStyle(p).display !== 'none').map((p) => p.textContent).join('')";

    /// Takes the style off once it is there.
    const WIPE: &str = "const wait = setInterval(() => {\
        if (getComputedStyle(document.querySelector('.seen')).display !== 'none') return;\
        clearInterval(wait);\
        document.adoptedStyleSheets = [];\
        document.title = 'wiped';\
        document.body.append('late');\
        }, 5)";

    pub fn answer(path: &str) -> Response<Vec<u8>> {
        let tell = format!("setInterval(() => parent.postMessage({LEFT}, '*'), 20)");
        let (body, policy) = match path {
            "/strict" => (PAGE.to_owned(), "default-src 'none'"),
            "/wipes" => (format!("{PAGE}<script>{WIPE}</script>"), ""),
            "/inner" => (format!("{PAGE}<script>{tell}</script>"), ""),
            "/frames" => (
                "<!doctype html><script>onmessage = (event) => { document.title = event.data }</script>\
                 <iframe src='pages://frame.test/inner'></iframe>"
                    .to_owned(),
                "",
            ),
            _ => (PAGE.to_owned(), ""),
        };
        let mut response = Response::builder().header("Content-Type", "text/html");
        if !policy.is_empty() {
            response = response.header("Content-Security-Policy", policy);
        }
        response.body(body.into_bytes()).expect("a response")
    }

    async fn eval(view: &Webview, script: &str) -> Option<String> {
        let (send, answer) = tokio::sync::oneshot::channel();
        let send = std::sync::Mutex::new(Some(send));
        view.eval_with_callback(script, move |json| {
            if let Some(send) = send.lock().expect("the sender").take() {
                let _ = send.send(json);
            }
        })
        .ok()?;
        let json = tokio::time::timeout(Duration::from_secs(2), answer).await;
        serde_json::from_str(&json.ok()?.ok()?).ok()
    }

    /// Waits until the script answers `expected`.
    async fn shows(view: &Webview, what: &str, script: &str, expected: &str) -> Result<(), String> {
        let started = Instant::now();
        let mut last = None;
        while started.elapsed() < Duration::from_secs(8) {
            last = eval(view, script).await;
            if last.as_deref() == Some(expected) {
                println!("ok   {what}");
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err(format!("{what}: {last:?}, not {expected:?}"))
    }

    pub async fn run(app: &AppHandle) -> Result<(), String> {
        adblock::use_engine(site_hides::engine(&[LIST.to_owned()]));
        let text = |error: tauri::Error| error.to_string();
        let parse = |url: &str| Url::parse(url).map_err(|error| error.to_string());
        let blank = WebviewUrl::External(parse("about:blank")?);
        let window = WebviewWindowBuilder::new(app, "page", blank)
            .visible(false)
            .build()
            .map_err(text)?;
        let view: &Webview = window.as_ref();
        content_rules::install(view);

        // A window of its own is readied while its first page loads already.
        let early = WebviewUrl::CustomProtocol(parse("pages://site.test/")?);
        let early = WebviewWindowBuilder::new(app, "early", early)
            .visible(false)
            .build()
            .map_err(text)?;
        shows(early.as_ref(), "a page not readied yet", LEFT, "12345").await?;
        content_rules::install(early.as_ref());
        shows(early.as_ref(), "a page that was open before", LEFT, "45").await?;

        let here = format!("location.href + ' ' + document.title + {LEFT}");
        for (what, url, left) in [
            ("its own rules, and no other's", "pages://site.test/", "45"),
            ("a site after a site", "pages://other.test/", "2345"),
            (
                "the site above, less an exception",
                "pages://www.site.test/",
                "2345",
            ),
            ("the site above", "pages://a.b.site.test/", "45"),
            (
                "a page that allows no styles",
                "pages://site.test/strict",
                "45",
            ),
            (
                "a page that drops the style",
                "pages://site.test/wipes",
                "wiped45",
            ),
        ] {
            view.navigate(parse(url)?).map_err(text)?;
            // The exception also keeps `.ad` there, and `.seen` tells that the answer came.
            shows(view, what, &here, &format!("{url} {left}")).await?;
        }

        view.eval("history.go(-4)").map_err(text)?;
        let other = "pages://other.test/ 2345";
        shows(view, "a page gone back to", &here, other).await?;

        view.navigate(parse("pages://site.test/frames")?)
            .map_err(text)?;
        shows(view, "a frame of another site", "document.title", "235").await?;

        view.navigate(parse("pages://site.test/")?).map_err(text)?;
        shows(view, "the site again", LEFT, "45").await?;
        for (what, on, left) in [
            ("switched off, the page open", false, "12345"),
            ("switched on again", true, "45"),
        ] {
            adblock::set_enabled(on);
            site_hides::ask_again(view);
            shows(view, what, LEFT, left).await?;
        }
        Ok(())
    }
}
