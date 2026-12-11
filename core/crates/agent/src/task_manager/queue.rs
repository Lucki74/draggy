//! The messages waiting behind a chat's running turn, and the notes the user adds to it while it runs.

use std::collections::BTreeMap;

use super::{ApprovalDelivery, Attachment, QueuedMessage, TaskManager, Turn};
use crate::js::trim_js;

impl TaskManager {
    /// Sends the chat's first queued message. A deleted chat drops its queue, since sending would bring it back.
    pub(super) fn dispatch_next(
        &mut self,
        chat_id: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> Option<Turn> {
        if !self.sessions.contains_key(chat_id) {
            self.set_queue(chat_id, Vec::new());
            return None;
        }
        let mut queue = self.queue(chat_id).to_vec();
        if queue.is_empty() {
            return None;
        }
        let next = queue.remove(0);
        self.set_queue(chat_id, queue);
        self.send(chat_id, &next.content, next.attachments, "", now, ids)
    }

    /// The messages waiting in each chat, in send order. A chat with none is absent.
    pub fn queues(&self) -> &BTreeMap<String, Vec<QueuedMessage>> {
        &self.queues
    }

    pub fn queue(&self, chat_id: &str) -> &[QueuedMessage] {
        self.queues.get(chat_id).map_or(&[], Vec::as_slice)
    }

    /// The notes waiting for each chat's running turn to read. A chat with none is absent.
    pub fn pending_steers(&self) -> &BTreeMap<String, Vec<String>> {
        &self.steers
    }

    pub(super) fn set_queue(&mut self, chat_id: &str, queue: Vec<QueuedMessage>) {
        if queue.is_empty() {
            self.queues.remove(chat_id);
        } else {
            self.queues.insert(chat_id.to_string(), queue);
        }
    }

    pub(super) fn set_steers(&mut self, chat_id: &str, notes: Vec<String>) {
        if notes.is_empty() {
            self.steers.remove(chat_id);
        } else {
            self.steers.insert(chat_id.to_string(), notes);
        }
    }

    /// A message for after the running turn, sent at once when none runs. Blank text with no files is dropped.
    pub fn enqueue(
        &mut self,
        chat_id: &str,
        content: &str,
        attachments: Option<Vec<Attachment>>,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> Option<Turn> {
        let has_files = attachments.as_ref().is_some_and(|files| !files.is_empty());
        if trim_js(content).is_empty() && !has_files {
            return None;
        }
        if !self.is_running(chat_id) {
            return self.send(chat_id, content, attachments, title, now, ids);
        }
        let mut queue = self.queue(chat_id).to_vec();
        queue.push(QueuedMessage {
            id: ids(),
            content: content.to_string(),
            attachments,
        });
        self.set_queue(chat_id, queue);
        None
    }

    pub fn edit_queued(&mut self, chat_id: &str, id: &str, content: &str) {
        let mut queue = self.queue(chat_id).to_vec();
        for item in queue.iter_mut().filter(|item| item.id == id) {
            item.content = content.to_string();
        }
        self.set_queue(chat_id, queue);
    }

    pub fn remove_queued(&mut self, chat_id: &str, id: &str) {
        let queue = self
            .queue(chat_id)
            .iter()
            .filter(|item| item.id != id)
            .cloned()
            .collect();
        self.set_queue(chat_id, queue);
    }

    /// Moves a queued message `offset` places; a move past either end does nothing.
    pub fn move_queued(&mut self, chat_id: &str, id: &str, offset: i64) {
        let mut queue = self.queue(chat_id).to_vec();
        let Some(from) = queue.iter().position(|item| item.id == id) else {
            return;
        };
        let Some(to) = (from as i64)
            .checked_add(offset)
            .and_then(|to| usize::try_from(to).ok())
            .filter(|to| *to < queue.len())
        else {
            return;
        };
        let item = queue.remove(from);
        queue.insert(to, item);
        self.set_queue(chat_id, queue);
    }

    /// Stops the chat's running turn, if any, and sends this message in its place.
    pub fn send_now(
        &mut self,
        chat_id: &str,
        content: &str,
        attachments: Option<Vec<Attachment>>,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> (Vec<ApprovalDelivery>, Option<Turn>) {
        let delivered = if self.is_running(chat_id) {
            self.stop(chat_id)
        } else {
            Vec::new()
        };
        (
            delivered,
            self.send(chat_id, content, attachments, title, now, ids),
        )
    }

    /// Takes a queued message out of line and sends it now, stopping the running turn.
    pub fn send_queued_now(
        &mut self,
        chat_id: &str,
        id: &str,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> (Vec<ApprovalDelivery>, Option<Turn>) {
        let Some(item) = self
            .queue(chat_id)
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            return (Vec::new(), None);
        };
        self.remove_queued(chat_id, id);
        self.send_now(chat_id, &item.content, item.attachments, title, now, ids)
    }

    /// A note for the running turn to read between passes. With no turn running it waits in the queue instead.
    pub fn steer(
        &mut self,
        chat_id: &str,
        content: &str,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> Option<Turn> {
        if trim_js(content).is_empty() {
            return None;
        }
        if !self.is_running(chat_id) || !self.sessions.contains_key(chat_id) {
            return self.enqueue(chat_id, content, None, title, now, ids);
        }
        let mut notes = self.steers.get(chat_id).cloned().unwrap_or_default();
        notes.push(content.to_string());
        self.set_steers(chat_id, notes);
        None
    }

    /// Takes back the note at `index`; false when there is none.
    pub fn unsteer(&mut self, chat_id: &str, index: usize) -> bool {
        let mut notes = self.steers.get(chat_id).cloned().unwrap_or_default();
        if index >= notes.len() {
            return false;
        }
        notes.remove(index);
        self.set_steers(chat_id, notes);
        true
    }

    /// The notes for the loop to read now. They are taken either way; a turn that was replaced or stopped reads none.
    pub fn take_steering(&mut self, turn: &Turn) -> Vec<String> {
        let notes = self.steers.remove(&turn.chat_id).unwrap_or_default();
        let current = self
            .runs
            .iter()
            .any(|run| run.chat_id == turn.chat_id && run.generation == turn.generation);
        if current { notes } else { Vec::new() }
    }
}
