//! Whole requests against a program that speaks Codex's protocol, so no account and no download is needed.

use super::*;

/// Answers as Codex's app-server does and writes every line it gets to `asked.log` in the account folder. A turn
/// whose input says `tool` calls one first.
const STAND_IN: &str = r#"#!/bin/sh
threads=0
finish() {
  echo '{"method":"item/agentMessage/delta","params":{"threadId":"'$1'","delta":"ok"}}'
  echo '{"method":"turn/completed","params":{"threadId":"'$1'","turn":{"id":"u","status":"completed"}}}'
}
while IFS= read -r line; do
  [ -n "$line" ] || continue
  printf '%s\n' "$line" >> asked.log
  id=${line#'{"id":'}; id=${id%%,*}
  thread=${line#*'"threadId":"'}; thread=${thread%%'"'*}
  case $line in
    *'"method":"account/read"'*) echo '{"id":'$id',"result":{"account":{}}}' ;;
    *'"method":"thread/start"'*)
      threads=$((threads + 1))
      echo '{"id":'$id',"result":{"thread":{"id":"t'$$-$threads'"}}}' ;;
    *'"method":"turn/start"'*'"text":"tool"'*)
      waiting=$thread
      echo '{"id":'$id',"result":{"turn":{"id":"u"}}}'
      echo '{"id":900,"method":"item/tool/call","params":{"threadId":"'$thread'","callId":"c'$$'","tool":"read","arguments":{}}}' ;;
    *'"method":"turn/start"'*)
      echo '{"id":'$id',"result":{"turn":{"id":"u"}}}'
      finish "$thread" ;;
    *'"id":900,'*) finish "$waiting" ;;
    *'"method":"initialized"'*) ;;
    *) echo '{"id":'$id',"result":{}}' ;;
  esac
done
"#;

/// What the last request brought.
#[derive(Default)]
struct Heard {
    text: String,
    call: Option<String>,
    state: Option<Value>,
}

impl AccountSink for Heard {
    fn delta(&mut self, delta: Delta) {
        self.text += &delta.content.unwrap_or_default();
        if let Some(call) = delta.tool_calls.first() {
            self.call = call["id"].as_str().map(str::to_owned);
        }
    }
    fn finish(&mut self, _: FinishReason, _: Usage) {}
    fn provider_state(&mut self, state: &ProviderState) {
        self.state = Some(json!({ "instanceId": state.instance_id, "state": state.state }));
    }
}

/// One chat with a stand-in Codex: its folder, its account and its messages after the system prompt.
struct Chat {
    dir: tempfile::TempDir,
    instance: &'static str,
    messages: Vec<Value>,
}

type Setup = (&'static str, &'static str, &'static [&'static str]);

impl Chat {
    fn new(instance: &'static str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        // Written by another process, so no test that forks meanwhile holds the file open for writing.
        let status = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
                "sh",
            ])
            .arg(dir.path().join("stand-in"))
            .arg(STAND_IN)
            .status()
            .expect("sh runs");
        assert!(status.success());
        Self {
            dir,
            instance,
            messages: Vec::new(),
        }
    }

    fn say(&mut self, message: Value) {
        let mut message = message;
        let id = format!("m{}", self.messages.len());
        message["draggy_ref"] = json!({ "id": id, "hash": id });
        self.messages.push(message);
    }

    async fn send(&mut self, (model, system, tools): Setup) -> Heard {
        let mut messages = vec![json!({ "role": "system", "content": system })];
        messages.extend(self.messages.iter().cloned());
        let tools: Vec<Value> = tools
            .iter()
            .map(|name| json!({ "type": "function", "function": { "name": name } }))
            .collect();
        let body = json!({ "messages": messages, "tools": tools });
        let instance = json!({ "id": self.instance, "type": "openai-account", "label": "" });
        let connection = draggy_providers::registry::InstanceConnection {
            instance: serde_json::from_value(instance).expect("instance"),
            entry: None,
            base_url: String::new(),
            api_key: String::new(),
            headers: Default::default(),
        };
        let call = AccountCall {
            body: &body,
            connection: &connection,
            model_id: model,
        };
        let program = self.dir.path().join("stand-in");
        let binary = async || Ok(program.to_string_lossy().into_owned());
        let mut heard = Heard::default();
        let pictures = self.dir.path().join("pictures");
        answer(&self.root(), pictures, binary, &call, &mut heard)
            .await
            .expect("answered");
        heard
    }

    /// The user's message and its reply, kept as the chat keeps them.
    async fn ask(&mut self, text: &str, setup: Setup) {
        self.say(json!({ "role": "user", "content": text }));
        let heard = self.send(setup).await;
        assert_eq!(heard.text, "ok");
        self.say(json!({ "role": "assistant", "content": "ok", "provider_state": heard.state }));
    }

    fn root(&self) -> String {
        self.dir.path().to_string_lossy().into_owned()
    }

    /// The parameters of every request of this method, in order.
    fn asked(&self, method: &str) -> Vec<Value> {
        let (home, _) = setup(&self.root(), self.instance).expect("home");
        std::fs::read_to_string(Path::new(&home).join("asked.log"))
            .expect("log")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("a line"))
            .filter(|line| line["method"] == method)
            .map(|line| line["params"].clone())
            .collect()
    }

    /// The model, the system prompt and the tools of each thread that was started.
    fn started(&self) -> Vec<Value> {
        let names = |tools: &Value| -> Vec<Value> {
            let tools = tools.as_array().cloned().unwrap_or_default();
            tools.iter().map(|tool| tool["name"].clone()).collect()
        };
        self.asked("thread/start")
            .iter()
            .map(|thread| {
                json!([
                    thread["model"],
                    thread["baseInstructions"],
                    names(&thread["dynamicTools"])
                ])
            })
            .collect()
    }
}

const PLAN: Setup = (
    "gpt-one",
    "Today's date: 1\nPlan first.",
    &["read", "search"],
);

#[tokio::test]
async fn another_model_prompt_or_tool_reaches_the_very_next_answer() {
    let changes: [(&str, Setup); 3] = [
        ("model", ("gpt-two", PLAN.1, PLAN.2)),
        ("prompt", (PLAN.0, "Today's date: 1\nDo the work.", PLAN.2)),
        ("tools", (PLAN.0, PLAN.1, &["read", "search", "web_search"])),
    ];
    for (instance, changed) in changes {
        let mut chat = Chat::new(instance);
        chat.ask("one", PLAN).await;
        chat.ask("two", changed).await;
        assert_eq!(chat.started(), [json!(PLAN), json!(changed)]);
        let told = &chat.asked("thread/inject_items")[0]["items"];
        assert_eq!(told[0]["content"][0]["text"], "one");
        assert_eq!(told[1]["content"][0]["text"], "ok");
        // The process is kept, so the change costs no new start.
        assert_eq!(chat.asked("initialize").len(), 1);

        chat.ask("three", changed).await;
        assert_eq!(chat.started().len(), 2);
    }
}

#[tokio::test]
async fn a_new_day_or_another_order_of_the_tools_keeps_the_thread() {
    let mut chat = Chat::new("same");
    chat.ask("one", PLAN).await;
    let tomorrow = ("gpt-one", "Today's date: 2\nPlan first.", PLAN.2);
    chat.ask("two", tomorrow).await;
    chat.ask("three", (PLAN.0, PLAN.1, &["search", "read"]))
        .await;
    assert_eq!(chat.started(), [json!(PLAN)]);
    assert_eq!(chat.asked("turn/start").len(), 3);
}

#[tokio::test]
async fn a_tool_loaded_during_a_turn_can_be_called_in_it() {
    let loaded: Setup = (PLAN.0, PLAN.1, &["read", "search", "calendar"]);
    for (instance, then, threads) in [("waits", PLAN, 1), ("loads", loaded, 2)] {
        let mut chat = Chat::new(instance);
        chat.say(json!({ "role": "user", "content": "tool" }));
        let call = chat.send(PLAN).await.call.expect("a call");
        let function = json!({ "name": "read", "arguments": "{}" });
        chat.messages.push(json!({ "role": "assistant", "content": "", "tool_calls": [{ "id": call, "function": function }] }));
        chat.messages
            .push(json!({ "role": "tool", "tool_call_id": call, "content": "a file" }));
        assert_eq!(chat.send(then).await.text, "ok");
        assert_eq!(chat.started().len(), threads, "{instance}");
        assert_eq!(chat.started().last(), Some(&json!(then)));
        if threads == 2 {
            let told = &chat.asked("thread/inject_items")[0]["items"];
            assert_eq!(told[2]["output"], "a file");
        }
    }
}
