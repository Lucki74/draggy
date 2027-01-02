//! Measures the window buttons of real windows on macOS, before and after full screen. AppKit needs the main thread,
//! which the test harness keeps for itself, so this target has its own `main`.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    if std::env::var_os("CI").is_none() {
        println!("top_row: skipped, since it takes over the whole display. CI=1 runs it");
        return;
    }
    let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).expect("temp home");
    // SAFETY: nothing else runs yet. It keeps the web view's storage out of the real Library folder.
    unsafe { std::env::set_var("CFFIXED_USER_HOME", home.path()) };
    let mut context = draggy_win::context();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .build(context)
        .expect("the app builds");
    let handle = app.handle().clone();
    std::thread::spawn(move || {
        let failures = buttons::run(&handle);
        for failure in &failures {
            eprintln!("FAILED {failure}");
        }
        println!("top_row: {} failed", failures.len());
        drop(home);
        std::process::exit(i32::from(!failures.is_empty()));
    });
    app.run(|_app, event| {
        // Closing the first window must not end the app, and the test with it.
        if let tauri::RunEvent::ExitRequested { api, .. } = event {
            api.prevent_exit();
        }
    });
}

#[cfg(target_os = "macos")]
mod buttons {
    use std::sync::mpsc::channel;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use objc2_app_kit::{NSView, NSWindow, NSWindowButton};
    use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

    /// Half of the 52px that the page's top row has on macOS.
    const MIDDLE: f64 = 26.0;

    /// A second window and one opened after the first closed, since AppKit shares toolbar state within an app.
    pub fn run(app: &AppHandle) -> Vec<String> {
        let mut failures = Vec::new();
        let first = open(app, "first");
        let second = open(app, "second");
        for window in [&first, &second] {
            failures.extend(expect_centered(window, "at the start"));
        }
        for (width, height) in [(760.0, 480.0), (1100.0, 700.0)] {
            let size = tauri::LogicalSize::new(width, height);
            first.set_size(size).expect("the size changes");
            sleep(Duration::from_millis(500));
            failures.extend(expect_centered(&first, "after a new size"));
        }
        for theme in [tauri::Theme::Dark, tauri::Theme::Light] {
            first.set_theme(Some(theme)).expect("the theme changes");
            sleep(Duration::from_millis(500));
            failures.extend(expect_centered(&first, "after a new theme"));
        }
        failures.extend(through_full_screen(&first));
        failures.extend(expect_centered(&second, "after the other's full screen"));
        first.destroy().expect("the window closes");
        // A window opened too early can get the closed one's address, and Tauri then drops the new one.
        if !within_seconds(20, || app.get_webview_window("first").is_none()) {
            failures.push("first: the window did not close".to_owned());
        }
        let third = open(app, "third");
        failures.extend(expect_centered(&third, "at the start"));
        failures.extend(through_full_screen(&third));
        failures
    }

    fn open(app: &AppHandle, label: &str) -> WebviewWindow {
        let window = WebviewWindowBuilder::new(app, label, WebviewUrl::default())
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .build()
            .expect("the window opens");
        draggy_win::top_row::center_window_buttons(&window).expect("the toolbar is set");
        window
    }

    fn through_full_screen(window: &WebviewWindow) -> Option<String> {
        for full in [true, false] {
            window.set_fullscreen(full).expect("full screen changes");
            if !within_seconds(20, || window.is_fullscreen().is_ok_and(|now| now == full)) {
                return Some(format!("{}: full screen did not change", window.label()));
            }
            // The state changes before the animation ends.
            sleep(Duration::from_secs(2));
        }
        expect_centered(window, "after full screen")
    }

    fn expect_centered(window: &WebviewWindow, moment: &str) -> Option<String> {
        let centered = within_seconds(3, || (middle(window) - MIDDLE).abs() < 0.6);
        (!centered).then(|| {
            let label = window.label();
            format!(
                "{label} window {moment}: the buttons' middle is at {}px",
                middle(window)
            )
        })
    }

    fn within_seconds(seconds: u64, holds: impl Fn() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(seconds) {
            if holds() {
                return true;
            }
            sleep(Duration::from_millis(100));
        }
        false
    }

    /// How far the close button's middle is from the window's top edge.
    fn middle(window: &WebviewWindow) -> f64 {
        let (sender, receiver) = channel();
        let handle = window.clone();
        window
            .run_on_main_thread(move || {
                let pointer = handle.ns_window().expect("a window");
                // SAFETY: Tauri's pointer is the live NSWindow of `handle`, and this runs on the main thread.
                let window = unsafe { &*(pointer as *const NSWindow) };
                let button = window
                    .standardWindowButton(NSWindowButton::CloseButton)
                    .expect("a close button");
                let view: &NSView = &button;
                let frame = view.convertRect_toView(view.bounds(), None);
                let height = window.frame().size.height;
                let _ = sender.send(height - frame.origin.y - frame.size.height / 2.0);
            })
            .expect("the main thread answers");
        receiver.recv().expect("a measurement")
    }
}
