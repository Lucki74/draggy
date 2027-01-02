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
    AskWindow, ChatStateEvent, ChatTurns, Launch, Outbox, REPLY_WAIT, Refused, TaskCommand,
    TasksEvent, Timing, TurnStart,
};
use crate::agent::events::{AgentEvent, EVENT_CHANNEL};
use crate::agent::spend::Prices;
use crate::agent::{BuildParts, app_parts};
use draggy_agent::budget::ProviderInstance;
use draggy_agent::task_manager::ChatSession;
use draggy_providers::cost::PriceTable;
use draggy_storage::StorageError;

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

/// The owner of core-runtime chats, when a window has started it. The "web" runtime never does.
pub(crate) fn chat_owner(app: &AppHandle) -> Option<Arc<ChatTurns>> {
    let state = app.state::<AppState>();
    state.chats.get().map(|core| Arc::clone(&core.turns))
}

/// What a whole-chat write answers for a chat the owner holds.
const HELD: &str = "The agent runtime holds this chat, so only it writes the chat's messages.";

/// Runs a write of a whole chat or of its messages, refused for a chat the owner holds: only the owner writes those.
pub(crate) fn unless_held(
    owner: Option<&ChatTurns>,
    chat_id: &str,
    write: impl FnOnce() -> Result<Value, StorageError>,
) -> Result<Value, StorageError> {
    match owner {
        Some(owner) => owner
            .unless_held(chat_id, write)
            .unwrap_or_else(|| Ok(super::storage::refused(HELD))),
        None => write(),
    }
}

/// Deletes chats, first letting the owner go of the ones that match so no save of theirs lands after the delete.
pub(crate) fn deleting<T>(
    owner: Option<&ChatTurns>,
    matches: impl Fn(&ChatSession) -> bool,
    delete: impl FnOnce() -> T,
) -> T {
    match owner {
        Some(owner) => owner.delete(matches, delete),
        None => delete(),
    }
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

/// Builds a turn from the window's setup and the chat as Rust holds it.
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
        // Given in every mode: a turn that starts in Turbo can be switched to Smart while it runs.
        if let Some(permission) = turn.request.permission.as_mut() {
            let user_data = &self.0.state::<AppState>().engines.user_data;
            permission.rater = crate::engines::risk::MODEL.shared(user_data);
        }
        turn.options.steering = Some(start.steering);
        let storage = self.0.state::<AppState>().storage.handle();
        let resumed = start
            .resume_research_run_id
            .zip(storage)
            .and_then(|(run_id, storage)| {
                super::research::resumed(&super::research::SESSIONS, &storage, &run_id)
            });
        if let Some((slot, prompt)) = resumed {
            turn.options.research = Some(super::research::ResumedRun::new(slot));
            turn.request.resume_research_prompt = Some(prompt);
        }
        turn.options.spend = Some(start.spend);
        offer_tools(
            &self.0,
            &mut turn.request,
            &turn.options,
            &turn.run_id,
            &turn.chat_id,
            turn.memories.as_ref(),
        );
        Ok((turn.request, app_parts(&self.0, turn.options)))
    }

    fn prices(&self) -> Arc<dyn Prices> {
        Arc::new(AppPrices(self.0.clone()))
    }
}

/// The app's price table and configured providers.
struct AppPrices(AppHandle);

impl Prices for AppPrices {
    fn table(&self) -> Option<Arc<PriceTable>> {
        super::pricing::price_table(&self.0)
    }

    fn instances(&self) -> Vec<ProviderInstance> {
        super::providers::provider_instances(&self.0)
    }

    fn now(&self) -> f64 {
        crate::agent::spend::system_now()
    }

    fn local_offset(&self, at: f64) -> Option<f64> {
        let storage = self.0.state::<AppState>().storage.handle()?;
        storage
            .local_offset(at)
            .map_err(
                |error| tracing::warn!(target: "agent.budget", %error, "the zone was not read"),
            )
            .ok()
    }
}

async fn task(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let answered = match payload::<TaskCommand>(args) {
        Ok(command) => {
            tauri::async_runtime::spawn_blocking(move || core_chats(&app).turns.command(command))
                .await
                .map_err(|error| IpcError::Failed(error.to_string()))?
        }
        // A chat the strict types refuse, such as a fork of one, cannot be read, and nothing was done.
        Err(error) => Err(Refused::NotRead(error)),
    };
    Ok(match answered {
        Ok(value) => json!({ "success": true, "value": value }),
        Err(Refused::Quitting) => refused("The app is quitting.".to_owned()),
        Err(Refused::NotRead(reason)) => {
            json!({ "success": false, "error": reason, "notRead": true })
        }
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
