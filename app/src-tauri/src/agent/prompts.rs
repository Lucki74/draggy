//! Questions a turn puts to the window while its worker thread waits: tool approvals, `ask_user`, research plans and
//! where commands run.
//! The window answers through `resolve_*`; stopping the run answers every open question with nothing.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use draggy_agent::agent_loop::{ApprovalAnswer, Clock, Unanswered};
use draggy_agent::prompts::CommandSandbox;
use draggy_agent::task_manager::CancelSignal;
use draggy_research::types::ResearchPlan;
use serde::{Deserialize, Serialize};

/// How often a waiting worker looks for a stop.
pub const PROMPT_POLL: Duration = Duration::from_millis(50);

/// One question of `ask_user`, with the options the user may pick from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct QuestionItem {
    pub text: String,
    pub options: Vec<String>,
    pub multiple: bool,
}

/// What `ask_user` shows: the question and any follow-ups asked together.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserQuestion {
    pub id: String,
    #[serde(flatten)]
    pub item: QuestionItem,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<QuestionItem>,
}

/// The user's answer: the options picked, anything typed, and the answers to the follow-ups in order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UserReply {
    pub choices: Vec<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<UserReply>,
}

/// An answer as the window sends it back.
#[derive(Debug, Clone, PartialEq)]
enum Answer {
    Approval(ApprovalAnswer),
    Reply(Option<UserReply>),
    Plan(Option<ResearchPlan>),
    Place(Result<Option<CommandSandbox>, Unanswered>),
}

/// When a wait gives up, as `clock` reads time.
pub struct Deadline<'a> {
    pub clock: &'a dyn Clock,
    pub limit: Duration,
}

struct Waiting {
    run_id: String,
    answer: SyncSender<Answer>,
}

/// The questions open right now, by id.
#[derive(Default)]
pub struct PromptBroker {
    waiting: Mutex<HashMap<String, Waiting>>,
}

impl PromptBroker {
    fn waiting(&self) -> MutexGuard<'_, HashMap<String, Waiting>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Opens question `id` for `run_id`, calls `show` once it can be answered, and waits for the answer. `None` when
    /// the run was stopped or its questions were cancelled.
    fn ask(
        &self,
        run_id: &str,
        id: &str,
        cancel: &CancelSignal,
        deadline: Option<Deadline<'_>>,
        show: impl FnOnce(),
    ) -> Option<Answer> {
        let (answer, answers) = mpsc::sync_channel(1);
        self.waiting().insert(
            id.to_owned(),
            Waiting {
                run_id: run_id.to_owned(),
                answer,
            },
        );
        show();
        let answered = wait(&answers, cancel, deadline);
        self.waiting().remove(id);
        answered
    }

    fn resolve(&self, id: &str, answer: Answer) -> bool {
        let Some(waiting) = self.waiting().remove(id) else {
            return false;
        };
        waiting.answer.try_send(answer).is_ok()
    }

    /// Waits for the user's answer to a tool approval.
    pub fn approval(
        &self,
        run_id: &str,
        id: &str,
        cancel: &CancelSignal,
        show: impl FnOnce(),
    ) -> Option<ApprovalAnswer> {
        match self.ask(run_id, id, cancel, None, show)? {
            Answer::Approval(answer) => Some(answer),
            _ => None,
        }
    }

    /// Waits for the user's reply to `ask_user`. `None` when they dismissed it.
    pub fn question(
        &self,
        run_id: &str,
        id: &str,
        cancel: &CancelSignal,
        show: impl FnOnce(),
    ) -> Option<UserReply> {
        match self.ask(run_id, id, cancel, None, show)? {
            Answer::Reply(reply) => reply,
            _ => None,
        }
    }

    /// Waits for the user to approve, edit or cancel a research plan.
    pub fn research_plan(
        &self,
        run_id: &str,
        id: &str,
        cancel: &CancelSignal,
        show: impl FnOnce(),
    ) -> Option<ResearchPlan> {
        match self.ask(run_id, id, cancel, None, show)? {
            Answer::Plan(plan) => plan,
            _ => None,
        }
    }

    /// Waits for the window to say where commands run, once it has done what `show` asked of the sandbox, until the
    /// deadline. Unanswered when the run was stopped, the deadline passed or the answer could not be read.
    pub fn sandbox(
        &self,
        run_id: &str,
        id: &str,
        cancel: &CancelSignal,
        deadline: Deadline<'_>,
        show: impl FnOnce(),
    ) -> Result<Option<CommandSandbox>, Unanswered> {
        match self.ask(run_id, id, cancel, Some(deadline), show) {
            Some(Answer::Place(place)) => place,
            _ => Err(Unanswered),
        }
    }

    pub fn resolve_sandbox(
        &self,
        id: &str,
        place: Result<Option<CommandSandbox>, Unanswered>,
    ) -> bool {
        self.resolve(id, Answer::Place(place))
    }

    pub fn resolve_approval(&self, id: &str, answer: ApprovalAnswer) -> bool {
        self.resolve(id, Answer::Approval(answer))
    }

    pub fn resolve_answer(&self, id: &str, reply: Option<UserReply>) -> bool {
        self.resolve(id, Answer::Reply(reply))
    }

    pub fn resolve_research_approval(&self, id: &str, plan: Option<ResearchPlan>) -> bool {
        self.resolve(id, Answer::Plan(plan))
    }

    /// Drops every question the run has open, which ends each wait with nothing.
    pub fn cancel_for(&self, run_id: &str) {
        self.waiting().retain(|_, waiting| waiting.run_id != run_id);
    }

    /// Whether any question is open, for tests and shutdown.
    pub fn is_empty(&self) -> bool {
        self.waiting().is_empty()
    }
}

fn wait(
    answers: &Receiver<Answer>,
    cancel: &CancelSignal,
    deadline: Option<Deadline<'_>>,
) -> Option<Answer> {
    let start = deadline.as_ref().map(|deadline| deadline.clock.now_ms());
    while !cancel.is_aborted() {
        if let (Some(deadline), Some(start)) = (&deadline, start)
            && deadline.clock.now_ms() - start >= deadline.limit.as_secs_f64() * 1000.0
        {
            return None;
        }
        match answers.recv_timeout(PROMPT_POLL) {
            Ok(answer) => return Some(answer),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Instant;

    use super::*;

    /// Runs `ask` on another thread, as the turn's worker does, once the question is showing.
    fn answered<T: Send + 'static>(
        broker: &Arc<PromptBroker>,
        cancel: &CancelSignal,
        ask: impl FnOnce(&PromptBroker, &CancelSignal, SyncSender<()>) -> T + Send + 'static,
        answer: impl FnOnce(&PromptBroker),
    ) -> T {
        let (shown, showing) = mpsc::sync_channel(1);
        let worker = {
            let broker = Arc::clone(broker);
            let cancel = cancel.clone();
            std::thread::spawn(move || ask(&broker, &cancel, shown))
        };
        showing.recv().expect("question shown");
        answer(broker);
        let got = worker.join().expect("worker");
        assert!(broker.is_empty());
        got
    }

    #[test]
    fn an_approval_comes_back_as_answered() {
        let broker = Arc::new(PromptBroker::default());
        let cancel = CancelSignal::new();
        let got = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.approval("run", "a1", cancel, || shown.send(()).expect("shown"))
            },
            |broker| {
                assert!(!broker.resolve_approval("other", ApprovalAnswer::Once));
                assert!(broker.resolve_approval("a1", ApprovalAnswer::Workspace));
            },
        );
        assert_eq!(got, Some(ApprovalAnswer::Workspace));
    }

    #[test]
    fn a_question_and_a_dismissal_come_back() {
        let broker = Arc::new(PromptBroker::default());
        let cancel = CancelSignal::new();
        let reply = UserReply {
            choices: vec!["Blue".to_owned()],
            text: "and green".to_owned(),
            more: Vec::new(),
        };
        let sent = reply.clone();
        let got = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.question("run", "q1", cancel, || shown.send(()).expect("shown"))
            },
            move |broker| assert!(broker.resolve_answer("q1", Some(sent))),
        );
        assert_eq!(got, Some(reply));
        let dismissed = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.question("run", "q2", cancel, || shown.send(()).expect("shown"))
            },
            |broker| assert!(broker.resolve_answer("q2", None)),
        );
        assert_eq!(dismissed, None);
    }

    #[test]
    fn a_research_plan_comes_back_edited() {
        let broker = Arc::new(PromptBroker::default());
        let cancel = CancelSignal::new();
        let edited = ResearchPlan {
            question: "Which is faster?".to_owned(),
            ..ResearchPlan::default()
        };
        let sent = edited.clone();
        let got = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.research_plan("run", "p1", cancel, || shown.send(()).expect("shown"))
            },
            move |broker| assert!(broker.resolve_research_approval("p1", Some(sent))),
        );
        assert_eq!(got, Some(edited));
    }

    #[test]
    fn cancelling_the_run_ends_every_wait_at_once() {
        let broker = Arc::new(PromptBroker::default());
        let cancel = CancelSignal::new();
        let started = Instant::now();
        let got = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.approval("run", "a2", cancel, || shown.send(()).expect("shown"))
            },
            |broker| broker.cancel_for("run"),
        );
        assert_eq!(got, None);
        let stopped = answered(
            &broker,
            &cancel,
            |broker, cancel, shown| {
                broker.question("run", "q3", cancel, || shown.send(()).expect("shown"))
            },
            |_| cancel.abort(),
        );
        assert_eq!(stopped, None);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// Each read is an hour after the last.
    struct Hours(std::cell::Cell<f64>);

    impl Clock for Hours {
        fn now_ms(&self) -> f64 {
            self.0.set(self.0.get() + 3_600_000.0);
            self.0.get()
        }

        fn wall_ms(&self) -> f64 {
            self.0.get()
        }
    }

    #[test]
    fn a_place_the_window_never_sends_ends_the_wait_at_its_limit() {
        let broker = Arc::new(PromptBroker::default());
        let (done, finished) = mpsc::sync_channel(1);
        let waiting = Arc::clone(&broker);
        std::thread::spawn(move || {
            let deadline = Deadline {
                clock: &Hours(std::cell::Cell::new(0.0)),
                limit: Duration::from_secs(60),
            };
            let place = waiting.sandbox("run", "x1", &CancelSignal::new(), deadline, || {});
            done.send(place).expect("finished");
        });
        // A guard so a wait that never ends fails here instead of hanging the suite.
        let place = finished.recv_timeout(Duration::from_secs(10));
        assert_eq!(place, Ok(Err(Unanswered)));
        assert!(broker.is_empty());
    }

    #[test]
    fn a_question_reads_as_the_window_sends_it() {
        let question = UserQuestion {
            id: "q".to_owned(),
            item: QuestionItem {
                text: "Which?".to_owned(),
                options: vec!["A".to_owned(), "B".to_owned()],
                multiple: true,
            },
            more: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&question).expect("json"),
            serde_json::json!({"id": "q", "text": "Which?", "options": ["A", "B"], "multiple": true})
        );
        let reply: UserReply =
            serde_json::from_value(serde_json::json!({"choices": ["A"], "text": ""}))
                .expect("reply");
        assert_eq!(reply.choices, ["A"]);
    }
}
