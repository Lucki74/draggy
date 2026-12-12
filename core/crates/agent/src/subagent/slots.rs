//! The queue child runs wait in for a slot, and the inbox of messages the user sends a running child. Both are plain
//! state: the host holds them behind its own lock and wakes the waiters each call names.

use std::collections::{BTreeMap, VecDeque};

use crate::js::trim_js;

/// A child waiting for a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotWaiter {
    pub id: u64,
    pub read_only: bool,
    /// The limit this child was queued under, so a later setting change does not reshape its wait.
    pub limit: usize,
}

/// What [`SlotScheduler::cancel`] found for the named child.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelOutcome {
    /// Taken out of the wait line before it started; no release is needed.
    Removed,
    /// Already holds a slot; the caller releases it when the child ends.
    Running,
    /// Neither waiting nor running (already cancelled, released, or never queued).
    Unknown,
}

/// Child runs in order. Read-only ones overlap up to their limit; a child that may edit waits for the rest and runs
/// alone. The head of the line blocks everyone behind it, so a waiting editor is never starved.
#[derive(Debug, Default)]
pub struct SlotScheduler {
    active: BTreeMap<u64, bool>,
    editing: bool,
    waiters: VecDeque<SlotWaiter>,
    next_id: u64,
}

impl SlotScheduler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues a child. Returns its id and every waiter that starts now, which may include it.
    pub fn enqueue(&mut self, read_only: bool, limit: usize) -> (u64, Vec<u64>) {
        self.next_id += 1;
        let id = self.next_id;
        self.waiters.push_back(SlotWaiter {
            id,
            read_only,
            limit,
        });
        (id, self.pump())
    }

    /// A running child ended. Releasing an id that does not hold a slot does nothing. Returns the waiters that start
    /// in its place.
    pub fn release(&mut self, id: u64) -> Vec<u64> {
        let Some(read_only) = self.active.remove(&id) else {
            return Vec::new();
        };
        if !read_only {
            self.editing = false;
        }
        self.pump()
    }

    /// Takes a child that was stopped while it waited out of the line. Returns whether it was removed, is already
    /// running, or is unknown, plus any waiters its leaving lets start.
    pub fn cancel(&mut self, id: u64) -> (CancelOutcome, Vec<u64>) {
        if let Some(index) = self.waiters.iter().position(|waiter| waiter.id == id) {
            self.waiters.remove(index);
            return (CancelOutcome::Removed, self.pump());
        }
        if self.active.contains_key(&id) {
            return (CancelOutcome::Running, Vec::new());
        }
        (CancelOutcome::Unknown, Vec::new())
    }

    pub fn running(&self) -> usize {
        self.active.len()
    }

    pub fn waiting(&self) -> usize {
        self.waiters.len()
    }

    fn pump(&mut self) -> Vec<u64> {
        let mut started = Vec::new();
        while let Some(next) = self.waiters.front().copied() {
            let running = self.active.len();
            let blocked = self.editing || running >= next.limit || (!next.read_only && running > 0);
            if blocked {
                break;
            }
            self.waiters.pop_front();
            self.active.insert(next.id, next.read_only);
            if !next.read_only {
                self.editing = true;
            }
            started.push(next.id);
        }
        started
    }
}

/// Messages the user sent each running child, by the id of the step that shows it, waiting for its next model request.
#[derive(Debug, Default)]
pub struct SubagentInbox {
    running: BTreeMap<String, Vec<String>>,
}

impl SubagentInbox {
    pub fn new() -> Self {
        Self::default()
    }

    /// The child shown by `step_id` started and takes messages from now on.
    pub fn open(&mut self, step_id: &str) {
        self.running.entry(step_id.to_string()).or_default();
    }

    /// Queues a message for a running child. Returns what now waits for it, or None when the child already ended or
    /// the text is empty.
    pub fn push(&mut self, step_id: &str, text: &str) -> Option<Vec<String>> {
        let message = trim_js(text);
        let queued = self
            .running
            .get_mut(step_id)
            .filter(|_| !message.is_empty())?;
        queued.push(message.to_string());
        Some(queued.clone())
    }

    /// Hands over the child's queued messages once each. The flag says whether any were waiting, so the view changed.
    pub fn take(&mut self, step_id: &str) -> (Vec<String>, bool) {
        let messages = self
            .running
            .get_mut(step_id)
            .map(std::mem::take)
            .unwrap_or_default();
        let changed = !messages.is_empty();
        (messages, changed)
    }

    pub fn pending(&self, step_id: &str) -> &[String] {
        self.running.get(step_id).map_or(&[], Vec::as_slice)
    }

    /// The child ended. True when it left messages unread, so the view changed.
    pub fn close(&mut self, step_id: &str) -> bool {
        self.running
            .remove(step_id)
            .is_some_and(|messages| !messages.is_empty())
    }
}
