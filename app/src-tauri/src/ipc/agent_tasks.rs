//! The channels of core-runtime chats: the window calls its task manager in Rust on `agent:task` and answers what
//! Rust asks on `agent:host-reply`. What Rust changed goes out on `chats:state` and `agent:tasks`, to the main window.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

use super::agent::{TurnBasis, TurnSetup, offer_tools, payload, refused, turn_browser_absence};
use super::{IpcError, Registry};
use crate::AppState;
use crate::agent::chats::{
    AskWindow, ChatStateEvent, ChatTurns, Launch, Outbox, REPLY_WAIT, TaskCommand, TasksEvent,
    Timing, TurnStart,
};
use crate::agent::events::{AgentEvent, EVENT_CHANNEL};
use crate::agent::{BuildParts, app_parts};

pub const CHAT_STATE_CHANNEL: &str = "chats:state";
pub const TASKS_CHANNEL: &str = "agent:tasks";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "agent:task" => task);
    register!(registry, "agent:host-reply" => host_reply);
}

/// The owner of core-runtime chats and the window it asks, made on the first `agent:task`, so the "web" runtime
/// never starts it.
pub struct CoreChats {
    pub turns: Arc<ChatTurns>,
    window: Arc<AskWindow>,
}

pub(crate) fn core_chats(app: &AppHandle) -> &CoreChats {
    let state = app.state::<AppState>().inner();
    state.chats.get_or_init(|| {
        let outbox: Arc<dyn Outbox> = Arc::new(MainWindow(app.clone()));
        let window = Arc::new(AskWindow::new(Arc::clone(&outbox), REPLY_WAIT));
        let turns = ChatTurns::new(
            state.storage.handle(),
            Arc::clone(&state.agent),
            outbox,
            Arc::clone(&window) as _,
            Arc::new(AppLaunch(app.clone())),
            Timing::default(),
        );
        CoreChats { turns, window }
    })
}

/// Sends each event to the main window only, never to the browser pane's webviews.
struct MainWindow(AppHandle);

impl MainWindow {
    fn send(&self, channel: &str, event: &impl serde::Serialize) {
        if let Err(error) = self.0.emit_to("main", channel, event) {
            tracing::warn!(target: "agent.chats", channel, %error, "event not delivered");
        }
    }
}

impl Outbox for MainWindow {
    fn chat_state(&self, event: &ChatStateEvent) {
        self.send(CHAT_STATE_CHANNEL, event);
    }

    fn tasks(&self, event: &TasksEvent) {
        self.send(TASKS_CHANNEL, event);
    }

    fn agent(&self, event: &AgentEvent) {
        self.send(EVENT_CHANNEL, event);
    }
}

/// Builds a turn the way `agent:run` does, from the window's setup and the chat as Rust holds it.
struct AppLaunch(AppHandle);

impl Launch for AppLaunch {
    fn prepare(
        &self,
        setup: Value,
        start: TurnStart,
    ) -> Result<(draggy_agent::agent_loop::TurnRequest, BuildParts), String> {
        let setup: TurnSetup =
            serde_json::from_value(setup).map_err(|error| format!("Invalid setup: {error}"))?;
        let basis = TurnBasis {
            run_id: start.run_id,
            chat_id: start.chat_id,
            messages: start.messages,
            is_continuation: start.is_continuation,
            seed: start.seed,
            compaction: start.compaction,
            plan: start.plan,
        };
        // Only the parent turn hears why the browser is missing; its children never get browser tools.
        let (installer, data_dir) = crate::ipc::browser::driver_parts(&self.0);
        let absence = tauri::async_runtime::block_on(turn_browser_absence(&installer, &data_dir));
        let mut turn = setup.into_turn(basis, absence)?;
        turn.options.steering = Some(start.steering);
        offer_tools(
            &self.0,
            &mut turn.request,
            &turn.options,
            &turn.run_id,
            &turn.chat_id,
        );
        Ok((turn.request, app_parts(&self.0, turn.options)))
    }
}

async fn task(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let command = match payload::<TaskCommand>(args) {
        Ok(command) => command,
        Err(error) => return Ok(refused(error)),
    };
    let answered =
        tauri::async_runtime::spawn_blocking(move || core_chats(&app).turns.command(command))
            .await
            .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(match answered {
        Ok(value) => json!({ "success": true, "value": value }),
        Err(error) => refused(error),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostReply {
    request_id: String,
    #[serde(default)]
    value: Value,
    error: Option<String>,
}

async fn host_reply(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let reply = match payload::<HostReply>(args) {
        Ok(reply) => reply,
        Err(error) => return Ok(refused(error)),
    };
    let answer = reply.error.map_or(Ok(reply.value), Err);
    let resolved = core_chats(&app).window.answer(&reply.request_id, answer);
    Ok(json!({ "success": true, "resolved": resolved }))
}
