//! Loads pages in a real WKWebView, watched as a pane tab is, to see what WebKit reports when a load fails, is stopped
//! or is overtaken. WebKit needs the main thread, which the test harness keeps, so this target has its own `main`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    // Without the harness nobody else reads the name filter, and these cases take some seconds.
    let filter = std::env::args().nth(1).unwrap_or_default();
    if !filter.starts_with('-') && !"browser_loads".contains(&filter) {
        println!("browser_loads: skipped, the filter names another test");
        return;
    }
    let home = tempfile::tempdir().expect("temp home");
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
        std::process::exit(i32::from(!failures.is_empty()));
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
            load_watch::watch(&webview, move |step| {
                followed.lock().expect("the load").step(step);
            })
            .map_err(|error| error.to_string())?;
            Ok(Self { webview, load })
        }

        fn go(&self, url: &str) -> Result<(), String> {
            self.load.lock().expect("the load").ask(url);
            let url = Url::parse(url).map_err(|error| error.to_string())?;
            self.webview
                .navigate(url)
                .map_err(|error| error.to_string())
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

        async fn shows(&self, url: &str) -> Result<(), String> {
            self.settled().await?;
            match (self.address(), self.now().failure()) {
                (address, None) if address == url => Ok(()),
                (address, failure) => Err(format!("it shows {address}, failure {failure:?}")),
            }
        }

        async fn failed_at(&self, url: &str) -> Result<(), String> {
            self.settled().await?;
            match (self.address(), self.now().failure()) {
                (address, Some(reason)) if address == url && !reason.is_empty() => Ok(()),
                (address, failure) => Err(format!("it shows {address}, failure {failure:?}")),
            }
        }
    }

    /// A server that answers every request with a small page after `wait`.
    fn serve(wait: Duration) -> Result<String, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                std::thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.read(&mut [0; 4096]);
                    std::thread::sleep(wait);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 9\r\nConnection: close\r\n\r\n<p>hi</p>",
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
        note("a link that fails", link_fails(app).await);
        note("a stopped load", stopped(app).await);
        note("a load overtaken by another", overtaken(app).await);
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

    async fn link_fails(app: &AppHandle) -> Result<(), String> {
        let (tab, good, dead) = (Tab::open(app, "link")?, serve(Duration::ZERO)?, dead()?);
        tab.go(&good)?;
        tab.shows(&good).await?;
        tab.webview
            .eval(format!("location.href = '{dead}'"))
            .map_err(|error| error.to_string())?;
        tab.until("failed", |load| load.failure().is_some()).await?;
        tab.failed_at(&dead).await?;
        // The page before it never left the view.
        tab.load.lock().expect("the load").leave_failure();
        tab.shows(&good).await
    }

    async fn stopped(app: &AppHandle) -> Result<(), String> {
        let (tab, good, slow) = (
            Tab::open(app, "stop")?,
            serve(Duration::ZERO)?,
            serve(SLOW)?,
        );
        tab.go(&good)?;
        tab.shows(&good).await?;
        // A link, so that WebKit already names the new address while the old page is on screen.
        tab.webview
            .eval(format!("location.href = '{slow}'"))
            .map_err(|error| error.to_string())?;
        tab.until("loading", PageLoad::loading).await?;
        if tab.address() != good {
            return Err(format!("the bar already shows {}", tab.address()));
        }
        load_watch::stop(&tab.webview).map_err(|error| error.to_string())?;
        tab.shows(&good).await?;
        // The answer arrives by now, and must not bring the page back.
        tokio::time::sleep(SLOW + Duration::from_secs(1)).await;
        tab.shows(&good).await
    }

    async fn overtaken(app: &AppHandle) -> Result<(), String> {
        let (tab, good, slow) = (
            Tab::open(app, "overtaken")?,
            serve(Duration::ZERO)?,
            serve(SLOW)?,
        );
        tab.go(&slow)?;
        tokio::time::sleep(Duration::from_millis(300)).await;
        tab.go(&good)?;
        // The end of the first load is reported during the second, and is not the second one's end.
        for _ in 0..25 {
            if tab.address() != good {
                return Err(format!("the bar shows {}", tab.address()));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tab.shows(&good).await
    }
}
