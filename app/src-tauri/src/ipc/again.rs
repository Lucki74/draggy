//! Tries again, by itself, what could not start because its saved keys or settings could not be read. A virus scanner
//! may hold those files for longer than one read waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The pauses before the tries, about a minute together.
const PAUSES: [Duration; 4] = [
    Duration::from_secs(3),
    Duration::from_secs(7),
    Duration::from_secs(15),
    Duration::from_secs(30),
];

/// How a start ended. Only what could not be read is worth another try.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Settled,
    Unread,
}

/// Counts the changes to one feature's settings. A change ends the tries that began before it.
pub struct Changes(AtomicU64);

impl Changes {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// Notes a change, and gives back the number that stands until the next one.
    pub fn note(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn is_latest(&self, change: u64) -> bool {
        self.0.load(Ordering::SeqCst) == change
    }
}

/// Runs `start` a few times over the next minute, away from the caller, until it settles or the settings change.
pub fn later(
    changes: &'static Changes,
    change: u64,
    start: impl Fn() -> Start + Send + Sync + 'static,
) {
    tauri::async_runtime::spawn(tries(changes, change, start));
}

pub(crate) async fn tries(
    changes: &Changes,
    change: u64,
    start: impl Fn() -> Start + Send + Sync + 'static,
) {
    let start = Arc::new(start);
    for pause in PAUSES {
        tokio::time::sleep(pause).await;
        if !changes.is_latest(change) {
            return;
        }
        let start = Arc::clone(&start);
        let ended = tokio::task::spawn_blocking(move || start()).await;
        if !matches!(ended, Ok(Start::Unread)) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use tokio::time::Instant;

    use super::*;

    /// Counts the tries of a start that cannot read its files `held` times. `on_try` runs in each.
    async fn tries_of(
        held: usize,
        changes: Arc<Changes>,
        on_try: impl Fn(&Changes) + Send + Sync + 'static,
    ) -> usize {
        let count = Arc::new(AtomicUsize::new(0));
        let (seen, inner) = (Arc::clone(&count), Arc::clone(&changes));
        let change = changes.note();
        tries(&changes, change, move || {
            on_try(&inner);
            if seen.fetch_add(1, Ordering::SeqCst) < held {
                Start::Unread
            } else {
                Start::Settled
            }
        })
        .await;
        count.load(Ordering::SeqCst)
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_held_past_the_first_tries_is_read_later_and_then_left_alone() {
        assert_eq!(tries_of(0, Arc::new(Changes::new()), |_| ()).await, 1);
        assert_eq!(tries_of(2, Arc::new(Changes::new()), |_| ()).await, 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_file_that_is_never_free_is_given_up_after_about_a_minute() {
        let begun = Instant::now();

        let count = tries_of(usize::MAX, Arc::new(Changes::new()), |_| ()).await;

        assert_eq!(count, PAUSES.len());
        let took = begun.elapsed().as_secs();
        assert!((50..=70).contains(&took), "{took} seconds");
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_to_the_settings_ends_the_tries() {
        let count = tries_of(usize::MAX, Arc::new(Changes::new()), |changes| {
            changes.note();
        });

        assert_eq!(count.await, 1);
    }
}
