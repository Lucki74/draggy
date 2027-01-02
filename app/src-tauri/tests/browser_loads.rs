//! Loads pages in a real WKWebView, watched as a pane tab is, to see what WebKit reports when a load fails, is stopped
//! or is overtaken. WebKit needs the main thread, which the test harness keeps, so this target has its own `main`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    // Without the harness nobody else reads the arguments, and these cases take some seconds.
    let mut arguments =
        std::env::args()
            .skip(1)
            .flat_map(|argument| match argument.split_once('=') {
                Some((option, value)) if option.starts_with("--") => {
                    vec![option.into(), value.into()]
                }
                _ => vec![argument],
            });
    let is_this = |name: String| "browser_loads".contains(&name);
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
        println!("browser_loads: skipped, the arguments do not ask for it");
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
        std::thread::sleep(std::time::Duration::from_secs(120));
        eprintln!("FAILED the cases did not finish in time");
        let _ = std::fs::remove_dir_all(left_behind);
        std::process::exit(1);
    });
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let failures = loads::run(&handle).await;
        for failure in &failures {
            eprintln!("FAILED {failure}");
        }
        println!("browser_loads: {} failed", failures.len());
        drop(home);
        let code = i32::from(!failures.is_empty());
        let _ = handle.run_on_main_thread(move || std::process::exit(code));
    });
    app.run(|_app, event| {
        // Without a window the app would end, and the test with it, before the cases have run.
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(target_os = "macos")]
mod loads {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use draggy_win::browser::load_watch;
    use draggy_win::browser::page_load::{LoadStep, PageLoad};
    use tauri::webview::PageLoadEvent;
    use tauri::{AppHandle, Url, Webview, WebviewUrl, WebviewWindowBuilder};

    /// How long the slow server takes to answer.
    const SLOW: Duration = Duration::from_secs(3);

    struct Tab {
        webview: Webview,
        load: Arc<Mutex<PageLoad>>,
    }

    impl Tab {
        /// A window whose page is followed as `create_tab` follows a tab's.
        fn open(app: &AppHandle, name: &str) -> Result<Self, String> {
            let load = Arc::new(Mutex::new(PageLoad::default()));
            let blank = Url::parse("about:blank").map_err(|error| error.to_string())?;
            let shown = load.clone();
            let window = WebviewWindowBuilder::new(app, name, WebviewUrl::External(blank))
                .visible(false)
                .on_page_load(move |_, payload| {
                    let step = match payload.event() {
                        PageLoadEvent::Started => LoadStep::Shown {
                            url: payload.url().to_string(),
                        },
                        PageLoadEvent::Finished => LoadStep::Finished,
                    };
                    shown.lock().expect("the load").step(step);
                })
                .build()
                .map_err(|error| error.to_string())?;
            let webview = window.as_ref().clone();
            let followed = load.clone();
            load_watch::watch(
                &webview,
                move |step| followed.lock().expect("the load").step(step),
                || panic!("the loads of a web view can be watched"),
            )
            .map_err(|error| error.to_string())?;
            Ok(Self { webview, load })
        }

        /// Sends the tab to an address as the pane does, which is `begin_load` there. Answers the request's number.
        fn go(&self, url: &str) -> Result<u64, String> {
            let request = self.load.lock().expect("the load").ask(url);
            let url = Url::parse(url).map_err(|error| error.to_string())?;
            load_watch::load(&self.webview, &url, request).map_err(|error| error.to_string())?;
            let (webview, load) = (self.webview.clone(), self.load.clone());
            tauri::async_runtime::spawn(async move {
                let awaits = || load.lock().expect("the load").awaits(request);
                load_watch::end_dropped(&webview, request, awaits).await;
            });
            Ok(request)
        }

        /// Fails if the bar leaves `url` within this time, or stops saying that it loads.
        async fn stays_loading(&self, url: &str, time: Duration) -> Result<(), String> {
            let started = Instant::now();
            while started.elapsed() < time {
                let (address, now) = (self.address(), self.now());
                if address != url || !now.loading() {
                    return Err(format!(
                        "after {:?} it shows {address}: {now:?}",
                        started.elapsed()
                    ));
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            Ok(())
        }

        /// Fails if the bar names anything but `url` in the first second, or before the page has loaded.
        async fn names_only(&self, url: &str) -> Result<(), String> {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(1) {
                let (address, now) = (self.address(), self.now());
                if address != url {
                    return Err(format!("it shows {address}: {now:?}"));
                }
                if !now.loading() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            // A machine too busy to begin the load by now may have the bar go back until it does.
            self.shows(url).await
        }

        fn eval(&self, script: &str) -> Result<(), String> {
            self.webview.eval(script).map_err(|error| error.to_string())
        }

        fn now(&self) -> PageLoad {
            self.load.lock().expect("the load").clone()
        }

        /// The address the bar would show.
        fn address(&self) -> String {
            let current = self.webview.url().map(|url| url.to_string());
            self.now().address(&current.unwrap_or_default()).to_owned()
        }

        async fn until(
            &self,
            what: &str,
            reached: impl Fn(&PageLoad) -> bool,
        ) -> Result<(), String> {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(10) {
                if reached(&self.now()) {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(format!("not {what} after 10 seconds: {:?}", self.now()))
        }

        async fn settled(&self) -> Result<(), String> {
            self.until("settled", |load| !load.loading()).await
        }

        /// The bar may settle on another page for a moment, where a load is slow to begin.
        async fn shows(&self, url: &str) -> Result<(), String> {
            self.until(&format!("at {url}"), |load| {
                !load.loading() && load.failure().is_none() && self.address() == url
            })
            .await
        }

        async fn failed_at(&self, url: &str) -> Result<(), String> {
            self.until(&format!("failed at {url}"), |load| {
                load.failure().is_some_and(|reason| !reason.is_empty()) && self.address() == url
            })
            .await
        }
    }

    /// A server that answers every request with a small page after `wait`, and `/slow` only after `SLOW`.
    fn serve(wait: Duration) -> Result<String, String> {
        serve_page(wait, "<p>hi</p>")
    }

    fn serve_page(wait: Duration, page: &'static str) -> Result<String, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let mut request = [0; 4096];
                    let _ = stream.read(&mut request);
                    let is_slow = request.starts_with(b"GET /slow");
                    std::thread::sleep(if is_slow { SLOW } else { wait });
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
                        page.len()
                    );
                });
            }
        });
        Ok(format!("http://{address}/"))
    }

    /// An address nothing listens on.
    fn dead() -> Result<String, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        Ok(format!("http://{address}/"))
    }

    pub async fn run(app: &AppHandle) -> Vec<String> {
        let mut failures = Vec::new();
        let mut note = |name: &str, result: Result<(), String>| {
            if let Err(why) = result {
                failures.push(format!("{name}: {why}"));
            }
        };
        note("a first page that fails", first_page_fails(app).await);
        note("a slow first page", slow_first_page(app).await);
        note("a link that fails", link_fails(app).await);
        note("a stopped link", stopped_link(app).await);
        note("a stopped address", stopped_address(app).await);
        note(
            "a stopped address over a page still loading",
            stopped_twice(app).await,
        );
        note("a load overtaken by another", overtaken(app).await);
        note("another part of the same page", same_page(app).await);
        note(
            "a part of the page a load leaves",
            part_during_load(app).await,
        );
        note(
            "a part of the page, not the next one",
            part_after_all(app).await,
        );
        note("an address while the page moves", restless_page(app).await);
        note("an address the page overrides", overridden(app).await);
        failures
    }

    async fn first_page_fails(app: &AppHandle) -> Result<(), String> {
        let (tab, dead) = (Tab::open(app, "first")?, dead()?);
        tab.go(&dead)?;
        tab.failed_at(&dead).await?;
        let good = serve(Duration::ZERO)?;
        tab.go(&good)?;
        tab.shows(&good).await
    }

    /// The empty page of a new tab is still loading when the first address is asked for, and arrives after that.
    async fn slow_first_page(app: &AppHandle) -> Result<(), String> {
        let (tab, slow) = (Tab::open(app, "slow")?, serve(SLOW)?);
        let blank = Url::parse("about:blank").map_err(|error| error.to_string())?;
        tab.webview
            .navigate(blank)
            .map_err(|error| error.to_string())?;
        tab.go(&slow)?;
        tab.stays_loading(&slow, SLOW / 2).await?;
        tab.shows(&slow).await
    }

    async fn link_fails(app: &AppHandle) -> Result<(), String> {
        let (tab, good, dead) = (Tab::open(app, "link")?, serve(Duration::ZERO)?, dead()?);
        tab.go(&good)?;
        tab.shows(&good).await?;
        tab.eval(&format!("location.href = '{dead}'"))?;
        tab.until("failed", |load| load.failure().is_some()).await?;
        tab.failed_at(&dead).await?;
        // The page before it never left the view.
        tab.load.lock().expect("the load").leave();
        tab.shows(&good).await
    }

    async fn stopped_link(app: &AppHandle) -> Result<(), String> {
        let (tab, good, slow) = (
            Tab::open(app, "stop-link")?,
            serve(Duration::ZERO)?,
            serve(SLOW)?,
        );
        tab.go(&good)?;
        tab.shows(&good).await?;
        // The page gives itself another address first, which is then the one that stays in the bar.
        let later = format!("{good}later");
        tab.eval(&format!(
            "history.pushState(0, '', '{later}'); location.href = '{slow}'"
        ))?;
        tab.until("loading", PageLoad::loading).await?;
        // WebKit already names the new address, while the old page is on screen.
        tab.stays_loading(&later, Duration::from_millis(300))
            .await?;
        load_watch::stop(&tab.webview).map_err(|error| error.to_string())?;
        tab.shows(&later).await?;
        // The answer arrives by now, and must not bring the page back.
        tokio::time::sleep(SLOW).await;
        tab.shows(&later).await
    }

    async fn stopped_address(app: &AppHandle) -> Result<(), String> {
        let (tab, good, slow) = (
            Tab::open(app, "stop")?,
            serve(Duration::ZERO)?,
            serve(SLOW)?,
        );
        tab.go(&good)?;
        tab.shows(&good).await?;
        tab.go(&slow)?;
        tab.stays_loading(&slow, Duration::from_millis(300)).await?;
        load_watch::stop(&tab.webview).map_err(|error| error.to_string())?;
        tab.shows(&good).await
    }

    /// Stop ends both loads, and WebKit reports the end of the newer one first.
    async fn stopped_twice(app: &AppHandle) -> Result<(), String> {
        let page = serve_page(Duration::ZERO, "<p>hi</p><img src='/slow'>")?;
        let (tab, slow) = (Tab::open(app, "stop-twice")?, other_site(&serve(SLOW)?));
        tab.go(&page)?;
        tab.until("on screen", |load| load.missing_address().is_none())
            .await?;
        let arrived = Instant::now();
        let request = tab.go(&slow)?;
        tab.until("begun", |load| !load.awaits(request)).await?;
        tab.stays_loading(&slow, Duration::from_millis(100)).await?;
        load_watch::stop(&tab.webview).map_err(|error| error.to_string())?;
        if arrived.elapsed() > SLOW * 5 / 6 {
            return Err("the machine is too busy, the page may have loaded before Stop".to_owned());
        }
        tab.shows(&page).await
    }

    async fn overtaken(app: &AppHandle) -> Result<(), String> {
        let (tab, first, second) = (Tab::open(app, "overtaken")?, serve(SLOW)?, serve(SLOW / 3)?);
        tab.go(&first)?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        tab.go(&second)?;
        // The end of the first load is reported during the second, and is not the second one's end.
        tab.stays_loading(&second, SLOW / 6).await?;
        tab.shows(&second).await
    }

    /// WebKit reports nothing at all for this one.
    async fn same_page(app: &AppHandle) -> Result<(), String> {
        let (tab, good) = (Tab::open(app, "part")?, serve(Duration::ZERO)?);
        for address in [
            good.clone(),
            format!("{good}#one"),
            format!("{good}#two"),
            good,
        ] {
            tab.go(&address)?;
            tab.shows(&address).await?;
        }
        Ok(())
    }

    /// The same server under a name that WebKit takes for another site, whose pages get a process of their own.
    fn other_site(url: &str) -> String {
        url.replace("127.0.0.1", "localhost")
    }

    /// WebKit moves within the old page and goes on with the other load.
    async fn part_during_load(app: &AppHandle) -> Result<(), String> {
        let (tab, good) = (Tab::open(app, "part-load")?, serve(Duration::ZERO)?);
        tab.go(&good)?;
        tab.shows(&good).await?;
        let slow = other_site(&serve(SLOW / 2)?);
        tab.go(&slow)?;
        tab.stays_loading(&slow, Duration::from_millis(300)).await?;
        tab.go(&format!("{good}#part"))?;
        tab.until("done with the part", |load| {
            load.missing_address().is_none()
        })
        .await?;
        if tab.address() != format!("{good}#part") {
            return Err(format!("it shows {}, not the old page", tab.address()));
        }
        tab.shows(&slow).await
    }

    /// On the same site WebKit gives up the other load for the move.
    async fn part_after_all(app: &AppHandle) -> Result<(), String> {
        let (tab, good) = (Tab::open(app, "part-after")?, serve(Duration::ZERO)?);
        tab.go(&good)?;
        tab.shows(&good).await?;
        let slow = format!("{good}slow");
        let request = tab.go(&slow)?;
        tab.until("begun", |load| !load.awaits(request)).await?;
        tab.stays_loading(&slow, Duration::from_millis(300)).await?;
        let part = format!("{good}#part");
        tab.go(&part)?;
        tab.shows(&part).await?;
        // The answer to the other one arrives by now, and must not bring its page.
        tokio::time::sleep(SLOW).await;
        tab.shows(&part).await
    }

    /// Between a request and the start of its load, WebKit looks idle when anything else on the page moves.
    async fn restless_page(app: &AppHandle) -> Result<(), String> {
        let page = "<iframe></iframe><iframe></iframe><script>
            setInterval(() => {
                for (const frame of document.querySelectorAll('iframe')) frame.src = '/?' + Math.random();
            }, 20);
        </script>";
        let restless = serve_page(Duration::ZERO, page)?;
        let slow = other_site(&serve(SLOW / 6)?);
        for attempt in 0..4 {
            let tab = Tab::open(app, &format!("restless-{attempt}"))?;
            tab.go(&restless)?;
            tab.settled().await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            tab.go(&slow)?;
            tab.names_only(&slow).await?;
        }
        Ok(())
    }

    /// The page sends itself elsewhere right after the request, which WebKit then drops without a word.
    async fn overridden(app: &AppHandle) -> Result<(), String> {
        let (tab, good) = (Tab::open(app, "overridden")?, serve(Duration::ZERO)?);
        tab.go(&good)?;
        tab.shows(&good).await?;
        let (asked, own) = (serve(Duration::ZERO)?, format!("{good}own"));
        tab.go(&asked)?;
        tab.eval(&format!("location.href = '{own}'"))?;
        tab.settled().await?;
        // Whichever of the two came last, the bar names the page that is there.
        let current = tab.webview.url().map_err(|error| error.to_string())?;
        tab.shows(current.as_str()).await
    }
}
