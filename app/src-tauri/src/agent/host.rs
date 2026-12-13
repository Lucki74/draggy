//! The ports a turn needs besides the model, the engine and the tools: the user it asks, the words it shows, the
//! skills on disk, message references, step ids and the clock.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use draggy_agent::agent_loop::{
    ApprovalAnswer, ApprovalRequest, Clock, CommandPlaces, DraggyRef, GenerationMetrics, IdSource,
    MessageRefs, PlanItem, TurnHost,
};
use draggy_agent::permissions::Grant;
use draggy_agent::prompts::CommandSandbox;
use draggy_agent::skills::{LoadedSkill, SkillLookup, SkillReader, SkillSource};
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_agent_tools::skills::FsSkillSource;
use draggy_agent_tools::{EnglishText, TextLookup};
use sha2::{Digest, Sha256};

use super::events::{EventBody, EventEmitter, SandboxAsk};
use super::prompts::PromptBroker;

/// The user's language: the words the window sent, English for the rest.
#[derive(Debug, Clone, Default)]
pub struct AppText(pub Arc<HashMap<String, String>>);

impl TextLookup for AppText {
    fn text(&self, key: &str) -> String {
        self.0
            .get(key)
            .cloned()
            .unwrap_or_else(|| EnglishText.text(key))
    }
}

/// The person driving the turn, reached through the window.
pub struct AppTurnHost {
    pub text: AppText,
    /// Nobody is there to answer, as for a scheduled task.
    pub unattended: bool,
    pub prompts: Arc<PromptBroker>,
    pub events: EventEmitter,
    pub cancel: CancelSignal,
    /// The plan as the model last wrote it.
    pub plan: Option<Vec<PlanItem>>,
    pub places: WindowPlaces,
}

/// The window's `commandPlace`, `sandboxSettled` and `setUpSandbox`, which own the sandbox's state and its setup.
pub struct WindowPlaces {
    pub prompts: Arc<PromptBroker>,
    pub events: EventEmitter,
    /// The run whose stop ends a wait.
    pub run_id: String,
    pub cancel: CancelSignal,
    pub asked: u64,
}

impl WindowPlaces {
    fn ask(&mut self, ask: SandboxAsk) -> Option<CommandSandbox> {
        self.asked += 1;
        let id = format!("{}-sandbox-{}", self.events.run_id, self.asked);
        let events = &self.events;
        self.prompts
            .sandbox(&self.run_id, &id, &self.cancel, || {
                events.emit(EventBody::Sandbox {
                    id: id.clone(),
                    ask,
                });
            })
            .flatten()
    }
}

impl CommandPlaces for WindowPlaces {
    fn place(&mut self) -> Option<CommandSandbox> {
        self.ask(SandboxAsk::Place)
    }

    fn settled(&mut self) {
        self.ask(SandboxAsk::Settled);
    }

    fn set_up(&mut self) {
        self.ask(SandboxAsk::SetUp);
    }
}

impl TurnHost for AppTurnHost {
    fn text(&self, key: &str) -> String {
        self.text.text(key)
    }

    fn can_ask(&self) -> bool {
        !self.unattended
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let events = &self.events;
        self.prompts
            .approval(&self.events.run_id, &request.id, &self.cancel, || {
                events.emit(EventBody::approval(request))
            })
    }

    fn on_grant(&mut self, grant: &Grant) {
        self.events.emit(EventBody::grant(grant));
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        self.plan.clone()
    }

    fn on_plan(&mut self, items: &[PlanItem]) {
        self.plan = Some(items.to_vec());
        self.events.emit(EventBody::Plan {
            items: items.to_vec(),
        });
    }

    fn on_child_metrics(&mut self, metrics: &GenerationMetrics) {
        self.events.emit(EventBody::ChildMetrics {
            metrics: metrics.clone(),
        });
    }

    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        Some(&mut self.places)
    }
}

/// The skills a slash command may load, from `tools::skill_source`: the app's library, the user's in the data folder
/// and the project's in `.draggy/skills`, with the switches the user set.
pub struct AppSkillReader(pub FsSkillSource);

impl SkillReader for AppSkillReader {
    fn read(&mut self, workspace_id: &str, id: &str) -> Option<LoadedSkill> {
        match self.0.lookup(workspace_id, id, None) {
            SkillLookup::Found { skill, .. } => Some(skill),
            SkillLookup::Missing { .. } => None,
        }
    }
}

/// `draggyRef` of `app/src/ai/providers.ts`: the message id and a SHA-256 of its role, text and attachments.
pub struct AppMessageRefs;

impl MessageRefs for AppMessageRefs {
    fn reference(&mut self, message: &Message) -> DraggyRef {
        let attachments: Vec<[&str; 3]> = message
            .attachments
            .iter()
            .flatten()
            .map(|file| {
                [
                    file.name.as_str(),
                    file.kind.as_str(),
                    file.content.as_str(),
                ]
            })
            .collect();
        let hashed = serde_json::json!([message.role, message.content, attachments]).to_string();
        let digest = Sha256::digest(hashed.as_bytes());
        DraggyRef {
            id: message.id.clone(),
            hash: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        }
    }
}

/// Milliseconds since the run started.
pub struct AppClock(pub Instant);

impl Clock for AppClock {
    fn now_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

/// Step ids unique across runs: the run's id and a count.
pub struct AppIdSource {
    pub prefix: String,
    pub next: u64,
}

impl IdSource for AppIdSource {
    fn next_id(&mut self) -> String {
        self.next += 1;
        format!("{}-{}", self.prefix, self.next)
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::task_manager::Attachment;

    use super::*;

    #[test]
    fn a_reference_hashes_as_the_renderer_does() {
        let message = Message {
            id: "m1".to_owned(),
            role: "user".to_owned(),
            content: "Héllo \"world\"\n\t\u{1} \u{2028} 😀".to_owned(),
            attachments: Some(vec![Attachment {
                name: "a.txt".to_owned(),
                kind: "text/plain".to_owned(),
                content: "x\\y".to_owned(),
            }]),
            ..Message::default()
        };
        // Both hashes are what `draggyRef` gives in Node for the same messages.
        assert_eq!(
            AppMessageRefs.reference(&message),
            DraggyRef {
                id: "m1".to_owned(),
                hash: "8a046d7cbfbc6594a8ca93a9011dd220a71b6d8d6fff60694a5526ab3b406c22".to_owned(),
            }
        );
        let bare = Message {
            role: "assistant".to_owned(),
            ..Message::default()
        };
        assert_eq!(
            AppMessageRefs.reference(&bare).hash,
            "1c2bb577d6043a4a1ed32eb6113c7f0f05fea3fff21d8a964b43d331eef59e3a"
        );
    }

    #[test]
    fn words_fall_back_to_english() {
        let text = AppText(Arc::new(HashMap::from([(
            "readSite".to_owned(),
            "Lu".to_owned(),
        )])));
        assert_eq!(text.text("readSite"), "Lu");
        assert_eq!(text.text("readingSite"), "Reading");
    }
}
