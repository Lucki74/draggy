//! A handler that panics still answers. Tauri never replies to a command whose task panicked, so without this the
//! window would wait for good.

use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};
use std::sync::Once;

use futures_util::FutureExt;

/// What the window is told.
pub const BROKEN: &str = "That stopped on an internal error.";

thread_local! {
    /// The source line of this thread's last panic.
    static PLACE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs `work` to its end. A panic comes back as the source line it happened in. Its message is left out, because it can
/// quote what the handler was given.
pub async fn caught<T>(work: impl Future<Output = T>) -> Result<T, String> {
    note_places();
    AssertUnwindSafe(work).catch_unwind().await.map_err(|_| {
        // The poll that panicked ran on this thread just now.
        let place = PLACE.with_borrow_mut(Option::take);
        place.unwrap_or_else(|| "unknown".to_owned())
    })
}

/// Only a panic hook is told where a panic happened. The one that was set before still runs.
fn note_places() {
    static SET: Once = Once::new();
    SET.call_once(|| {
        let before = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            let place = info
                .location()
                .map(|at| format!("{}:{}", at.file(), at.line()));
            PLACE.with_borrow_mut(|last| *last = place);
            before(info);
        }));
    });
}

#[cfg(test)]
mod tests {
    use super::caught;

    fn run<T>(work: impl Future<Output = T>) -> Result<T, String> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(caught(work))
    }

    #[test]
    fn work_that_ends_gives_its_answer() {
        assert_eq!(run(async { 7 }), Ok(7));
    }

    #[test]
    fn work_that_panics_ends_with_the_line_and_not_the_message() {
        let argument = String::from("my-password");
        let line = line!() + 3;
        let work = async move {
            tokio::task::yield_now().await;
            panic!("not a key: {argument}");
        };
        let place = run::<()>(work).unwrap_err();
        assert!(place.ends_with(&format!("broken.rs:{line}")), "{place}");
        assert!(!place.contains("password"), "{place}");
    }
}
