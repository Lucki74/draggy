//! Loads the rater on first use and drops it after a quiet spell, so the model holds no memory while nobody runs
//! commands.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::{Rater, RaterError, Rating, Shell};

type Loader = dyn Fn() -> Result<Box<dyn Rater>, RaterError> + Send + Sync;

pub struct Lazy {
    loader: Box<Loader>,
    idle: Duration,
    state: Mutex<Option<(Box<dyn Rater>, Instant)>>,
}

impl std::fmt::Debug for Lazy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lazy")
            .field("idle", &self.idle)
            .field("loaded", &self.loaded())
            .finish()
    }
}

impl Lazy {
    pub fn new(
        idle: Duration,
        loader: impl Fn() -> Result<Box<dyn Rater>, RaterError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            loader: Box::new(loader),
            idle,
            state: Mutex::new(None),
        }
    }

    pub fn loaded(&self) -> bool {
        self.state.lock().map(|s| s.is_some()).unwrap_or(false)
    }

    /// Drops the model when it has not been used for the idle time. Returns whether it did.
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let stale = state
            .as_ref()
            .is_some_and(|(_, used)| now.saturating_duration_since(*used) >= self.idle);
        if stale {
            *state = None;
            tracing::debug!(target: "risk", "risk model unloaded after idle");
        }
        stale
    }

    /// Drops the model now, as after a reinstall.
    pub fn unload(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = None;
        }
    }
}

impl Rater for Lazy {
    fn rate(&self, command: &str, shell: Shell) -> Result<Rating, RaterError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| RaterError::Engine("the rater lock is poisoned".into()))?;
        if state.is_none() {
            *state = Some(((self.loader)()?, Instant::now()));
        }
        let (rater, used) = state.as_mut().expect("loaded above");
        *used = Instant::now();
        rater.rate(command, shell)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::{Band, FixedRater};

    #[test]
    fn loads_once_and_unloads_when_idle() {
        let loads = Arc::new(AtomicUsize::new(0));
        let counter = loads.clone();
        let lazy = Lazy::new(Duration::from_secs(60), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FixedRater::default()))
        });
        assert!(!lazy.loaded());
        assert_eq!(lazy.rate("ls", Shell::Bash).unwrap().band, Band::NotFlagged);
        lazy.rate("pwd", Shell::Bash).unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1);
        assert!(!lazy.unload_if_idle(Instant::now()));
        assert!(lazy.unload_if_idle(Instant::now() + Duration::from_secs(61)));
        assert!(!lazy.loaded());
        lazy.rate("ls", Shell::Bash).unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_failed_load_is_reported_and_retried_next_time() {
        let lazy = Lazy::new(Duration::from_secs(60), || Err(RaterError::Missing));
        assert_eq!(lazy.rate("ls", Shell::Bash), Err(RaterError::Missing));
        assert!(!lazy.loaded());
    }
}
