//! The agent's acting steps under way, by the id their caller gave them, so a stop ends the steps of its own turn only.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::oneshot;

type Stops = HashMap<String, oneshot::Sender<()>>;

#[derive(Default)]
pub struct RunningSteps(Mutex<Stops>);

/// One step from its first moment, before it may wait for the browser. Forgotten once dropped.
pub struct RunningStep<'a> {
    steps: &'a RunningSteps,
    id: &'a str,
    stopped: oneshot::Receiver<()>,
}

impl Drop for RunningStep<'_> {
    fn drop(&mut self) {
        self.steps.lock().remove(self.id);
    }
}

impl RunningStep<'_> {
    /// Does the step's work until it ends, or until the step is stopped, which gives None. A stop is looked at first,
    /// so an answer that comes with it or after it no longer moves the work on.
    pub async fn run<T>(mut self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            Ok(()) = &mut self.stopped => None,
            out = work => Some(out),
        }
    }
}

impl RunningSteps {
    fn lock(&self) -> MutexGuard<'_, Stops> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn begin<'a>(&'a self, id: &'a str) -> RunningStep<'a> {
        let (stop, stopped) = oneshot::channel();
        self.lock().insert(id.to_owned(), stop);
        RunningStep {
            steps: self,
            id,
            stopped,
        }
    }

    /// Stops the step with this id. False when it has ended.
    pub fn stop(&self, id: &str) -> bool {
        let step = self.lock().remove(id);
        step.is_some_and(|stop| stop.send(()).is_ok())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::future::{pending, ready};

    use tokio::task::yield_now;

    use super::*;

    /// A step that asks the user first and then clicks, as the site gate and a click do.
    async fn ask_then_click(answer: oneshot::Receiver<()>, clicked: &Cell<bool>) {
        if answer.await.is_ok() {
            yield_now().await;
            clicked.set(true);
        }
    }

    #[tokio::test]
    async fn an_answer_after_the_stop_does_nothing_on_the_page() {
        let (steps, clicked) = (RunningSteps::default(), Cell::new(false));
        let (allow, answer) = oneshot::channel();
        let run = steps.begin("a").run(ask_then_click(answer, &clicked));
        let user = async {
            yield_now().await;
            assert!(steps.stop("a"));
            // Both are there when the step looks again.
            let _ = allow.send(());
        };
        let (out, ()) = tokio::join!(run, user);
        assert_eq!(out, None);
        assert!(!clicked.get());
        assert!(!steps.stop("a"), "a stopped step is forgotten");
    }

    #[tokio::test]
    async fn a_stop_right_after_the_answer_still_comes_before_the_click() {
        let (steps, clicked) = (RunningSteps::default(), Cell::new(false));
        let (allow, answer) = oneshot::channel();
        let run = steps.begin("a").run(ask_then_click(answer, &clicked));
        let user = async {
            yield_now().await;
            allow.send(()).unwrap();
            assert!(steps.stop("a"));
        };
        let (out, ()) = tokio::join!(run, user);
        assert_eq!(out, None);
        assert!(!clicked.get());
    }

    #[tokio::test]
    async fn a_stop_ends_its_own_step_only() {
        let (steps, clicked) = (RunningSteps::default(), Cell::new(false));
        let (allow, answer) = oneshot::channel();
        let other = steps.begin("other").run(ask_then_click(answer, &clicked));
        let mine = steps.begin("mine").run(pending::<()>());
        let user = async {
            yield_now().await;
            assert!(steps.stop("mine"));
            allow.send(()).unwrap();
        };
        let (other, mine, ()) = tokio::join!(other, mine, user);
        assert_eq!((other, mine), (Some(()), None));
        assert!(clicked.get());
    }

    #[tokio::test]
    async fn a_step_stopped_while_it_waits_for_the_browser_never_starts() {
        let (steps, clicked) = (RunningSteps::default(), Cell::new(false));
        let step = steps.begin("a");
        assert!(steps.stop("a"));
        let out = step.run(async { clicked.set(true) }).await;
        assert_eq!(out, None);
        assert!(!clicked.get());
    }

    #[tokio::test]
    async fn a_step_that_ended_cannot_be_stopped() {
        let steps = RunningSteps::default();
        assert_eq!(steps.begin("a").run(ready(1)).await, Some(1));
        assert!(!steps.stop("a"));
        assert!(steps.lock().is_empty());
    }
}
