//! The messages waiting behind a chat's running turn, and the notes the user adds to it while it runs.

use std::collections::BTreeMap;

use super::line::Outgoing;
use super::{AgentTurn, QueuedMessage, TaskManager, Turn};
use crate::js::trim_js;

impl TaskManager {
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

    /// The queues kept from an earlier launch, before any command runs.
    pub fn restore_queues(&mut self, queues: BTreeMap<String, Vec<QueuedMessage>>) {
        for (chat_id, queue) in queues {
            self.set_queue(&chat_id, queue);
        }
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

    /// Notes the turn ended before reading wait at the front of the queue.
    pub(super) fn queue_unread_steers(&mut self, chat_id: &str, ids: &mut dyn FnMut() -> String) {
        let Some(unread) = self.steers.remove(chat_id) else {
            return;
        };
        let mut queue: Vec<QueuedMessage> = unread
            .into_iter()
            .map(|content| QueuedMessage {
                id: ids(),
                content,
                ..QueuedMessage::default()
            })
            .collect();
        queue.extend(self.queue(chat_id).iter().cloned());
        self.set_queue(chat_id, queue);
    }

    /// A message for after the running turn, sent at once when none runs. Blank text with no files is dropped.
    pub fn enqueue(
        &mut self,
        chat_id: &str,
        send: Outgoing,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let has_files = send
            .attachments
            .as_ref()
            .is_some_and(|files| !files.is_empty());
        if trim_js(&send.content).is_empty() && !has_files {
            return;
        }
        if !self.is_running(chat_id) {
            self.send(chat_id, send, now, ids);
            return;
        }
        let mut queue = self.queue(chat_id).to_vec();
        queue.push(QueuedMessage {
            id: ids(),
            content: send.content,
            attachments: send.attachments,
            typed_text: send.typed_text,
            agent: send.agent,
        });
        self.set_queue(chat_id, queue);
    }

    /// The new wording may be another command, or none, so the typed line and the agent change with it.
    pub fn edit_queued(
        &mut self,
        chat_id: &str,
        id: &str,
        content: &str,
        typed_text: Option<String>,
        agent: Option<AgentTurn>,
    ) {
        let mut queue = self.queue(chat_id).to_vec();
        for item in queue.iter_mut().filter(|item| item.id == id) {
            item.content = content.to_string();
            item.typed_text.clone_from(&typed_text);
            item.agent.clone_from(&agent);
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

    /// Puts cleared messages back ahead of the queue, each once. They wait there: nothing is sent, and a chat that
    /// is gone stays gone.
    pub fn restore_queued(&mut self, chat_id: &str, items: Vec<QueuedMessage>) {
        if self.session(chat_id).is_none() {
            return;
        }
        let queue = self.queue(chat_id).to_vec();
        let mut back = items;
        back.retain(|item| queue.iter().all(|held| held.id != item.id));
        back.extend(queue);
        self.set_queue(chat_id, back);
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

    /// Stops the chat's running turn, if any, and sends this message in its place. It takes over the engine too:
    /// chats waiting in line go on waiting.
    pub fn send_now(
        &mut self,
        chat_id: &str,
        send: Outgoing,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let stopped = self.is_running(chat_id) && self.halt(chat_id, ids);
        self.send_in_order(chat_id, send, true, now, ids);
        // The new turn may run in the cloud, or not start at all, and then the engine is free.
        if stopped {
            self.release_engine(now, ids);
        }
    }

    /// Takes a queued message out of line and sends it now, stopping the running turn. It goes with the typed
    /// text and agent it was queued with, as it would after the turn.
    pub fn send_queued_now(
        &mut self,
        chat_id: &str,
        id: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let Some(item) = self
            .queue(chat_id)
            .iter()
            .find(|item| item.id == id)
            .cloned()
        else {
            return;
        };
        self.remove_queued(chat_id, id);
        let send = Outgoing {
            content: item.content,
            attachments: item.attachments,
            typed_text: item.typed_text,
            agent: item.agent,
            title: String::new(),
        };
        self.send_now(chat_id, send, now, ids);
    }

    /// A note for the running turn to read between passes. With no turn writing a reply it waits in the queue.
    pub fn steer(
        &mut self,
        chat_id: &str,
        content: &str,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        if trim_js(content).is_empty() {
            return;
        }
        let writing = self
            .runs
            .iter()
            .any(|run| run.chat_id == chat_id && run.message_id.is_some());
        if !writing {
            let send = Outgoing {
                content: content.to_string(),
                title: title.to_string(),
                ..Outgoing::default()
            };
            self.enqueue(chat_id, send, now, ids);
            return;
        }
        let mut notes = self.steers.get(chat_id).cloned().unwrap_or_default();
        notes.push(content.to_string());
        self.set_steers(chat_id, notes);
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

    /// The notes for the loop to read now. They are taken either way; a turn that was replaced reads none.
    pub fn take_steering(&mut self, turn: &Turn) -> Vec<String> {
        let notes = self.steers.remove(&turn.chat_id).unwrap_or_default();
        if self.is_latest(turn) {
            notes
        } else {
            Vec::new()
        }
    }
}
