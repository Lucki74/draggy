//! The cloud pictures being drawn, by request id, so a stop reaches them.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, PoisonError};

use tokio_util::sync::CancellationToken;

/// A job is in here from its start until its picture may be saved or it was stopped, whichever comes first.
#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, CancellationToken>>);

impl Jobs {
    /// What `work` gives, or None once the job was stopped, even when the work ended at the same moment. A stop drops
    /// the work, which closes its connection.
    pub async fn run<T>(&self, id: &str, work: impl Future<Output = T>) -> Option<T> {
        let stop = CancellationToken::new();
        self.lock().insert(id.to_owned(), stop.clone());
        let done = tokio::select! {
            done = work => Some(done),
            () = stop.cancelled() => None,
        };
        self.lock().remove(id).and(done)
    }

    /// Stops a job. False when none has this id, or its picture is already being saved.
    pub fn cancel(&self, id: &str) -> bool {
        let job = self.lock().remove(id);
        job.inspect(CancellationToken::cancel).is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
