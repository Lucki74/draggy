use super::*;

#[test]
fn a_message_without_an_id_takes_its_position_only_inside_a_list() {
    let chat: Chat = serde_json::from_value(json!({
        "id": "c",
        "messages": [{"role": "user", "id": 0}, {"role": "user", "id": "kept"}],
    }))
    .unwrap();
    let ids: Vec<String> = chat
        .messages
        .unwrap_or_default()
        .into_iter()
        .map(|message| message.id)
        .collect();
    assert_eq!(ids, ["message-0", "kept"]);
}

#[test]
fn keeps_a_message_key_order_as_sent() {
    let message: Message =
        serde_json::from_value(json!({"role": "user", "content": "hi", "id": "m"})).unwrap();
    let map = message.to_map();
    let keys: Vec<&str> = map.keys().map(String::as_str).collect();
    assert_eq!(keys, ["role", "content", "id"]);
}

#[test]
fn a_preview_leaves_out_only_the_content_of_large_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let large = "x".repeat(300 * 1024);
    let chat = |id: &str, files: Value| -> Chat {
        serde_json::from_value(json!({
            "id": id,
            "messages": [{"role": "user", "id": "m1", "content": "look", "attachments": files}],
        }))
        .unwrap()
    };
    let small = json!({"name": "n.txt", "type": "text/plain", "content": "body"});
    let picture = json!({"name": "p.png", "type": "image/png", "content": large});
    storage
        .save_chat(&chat("mixed", json!([picture, small])))
        .unwrap();
    storage.save_chat(&chat("small", json!([small]))).unwrap();
    let files = |chat: Chat| -> Vec<(String, String)> {
        let message = chat.messages.unwrap().remove(0);
        assert_eq!(message.fields["content"], "look");
        message
            .attachments
            .into_iter()
            .map(|file| (file.name, file.content))
            .collect()
    };
    let named = |name: &str, content: &str| (name.to_string(), content.to_string());

    let (preview, left_out) = storage.load_chat_preview("mixed").unwrap().unwrap();
    assert!(left_out);
    assert_eq!(files(preview), [named("p.png", ""), named("n.txt", "body")]);
    let whole = storage.load_chat("mixed").unwrap().unwrap();
    assert_eq!(
        files(whole),
        [named("p.png", &large), named("n.txt", "body")]
    );

    let (preview, left_out) = storage.load_chat_preview("small").unwrap().unwrap();
    assert!(!left_out);
    assert_eq!(files(preview), [named("n.txt", "body")]);
    assert!(storage.load_chat_preview("gone").unwrap().is_none());
}

#[test]
fn a_saved_chat_is_found_by_search_and_gone_after_delete() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let chat: Chat = serde_json::from_value(json!({
            "id": "chat-1",
            "title": "Kubernetes notes",
            "messages": [{"role": "user", "id": "m1", "content": "how do I tune the ingress controller"}],
        }))
        .unwrap();
    storage.save_chat(&chat).unwrap();
    let hits = storage.search_chats("ingress");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].chat_id, "chat-1");
    assert!(hits[0].excerpt.contains("[ingress]"));
    assert!(storage.search_chats("unrelated").is_empty());
    storage.delete_chat("chat-1").unwrap();
    assert!(storage.search_chats("ingress").is_empty());
}

#[test]
fn a_search_result_leaves_out_the_marks_for_sources() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    let text =
        "The museum opens at ten. [s1.1] Entry is free. [s1.2,s2.1] Array [1] and [start] stay";
    let messages = |steps: Value| json!([{"role": "assistant", "id": "m1", "content": "", "textContent": text, "steps": steps}]);
    for (id, steps) in [
        ("marked", json!([{"cited": {"id": "s1"}}])),
        ("old", json!([])),
    ] {
        let chat = json!({"id": id, "title": id, "messages": messages(steps)});
        storage
            .save_chat(&serde_json::from_value(chat).unwrap())
            .unwrap();
    }
    let mut hits = storage.search_chats("museum");
    hits.sort_by(|one, other| one.chat_id.cmp(&other.chat_id));
    assert!(
        hits[0].excerpt.contains("ten. Entry is free. Array [1]"),
        "{}",
        hits[0].excerpt
    );
    assert!(hits[1].excerpt.contains("[s1.1]"), "{}", hits[1].excerpt);
}

#[test]
fn one_chat_loads_by_its_id_alone() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    for id in ["a", "b"] {
        let chat: Chat = serde_json::from_value(json!({
            "id": id,
            "generation": {"model": format!("model-{id}")},
            "messages": [{"role": "user", "id": "m1", "content": id}],
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
    }
    let found = storage.load_chat("b").unwrap().expect("chat b");
    assert_eq!(found.id.as_deref(), Some("b"));
    assert_eq!(found.generation, Some(json!({"model": "model-b"})));
    assert_eq!(found.messages.map(|messages| messages.len()), Some(1));
    assert_eq!(storage.load_chat("missing").unwrap(), None);
}

#[test]
fn a_listed_chat_says_its_last_reply_failed() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    for (id, failed) in [("broke", [false, true]), ("recovered", [true, false])] {
        let messages: Vec<Value> = failed
            .iter()
            .enumerate()
            .map(|(index, failed)| {
                json!({"role": "assistant", "id": format!("{id}{index}"), "content": "", "failed": failed})
            })
            .collect();
        let chat: Chat = serde_json::from_value(
            json!({"id": id, "title": id, "updatedAt": 1, "messages": messages}),
        )
        .unwrap();
        storage.save_chat(&chat).unwrap();
    }
    for listed in storage.list_chats().unwrap() {
        assert_eq!(listed.failed, listed.chat.id.as_deref() == Some("broke"));
    }
}

#[test]
fn listed_chats_are_the_loaded_ones_without_their_messages() {
    let dir = tempfile::tempdir().unwrap();
    let storage = Storage::open(dir.path()).unwrap();
    for (id, count) in [("a", 0), ("b", 3)] {
        let messages: Vec<Value> = (0..count)
            .map(|index| json!({"role": "user", "id": format!("{id}{index}"), "content": id}))
            .collect();
        let chat: Chat = serde_json::from_value(json!({
            "id": id,
            "title": format!("Chat {id}"),
            "updatedAt": count,
            "pinned": true,
            "generation": {"model": id},
            "compaction": {"summary": "Notes", "upToMessageId": "b0"},
            "messages": messages,
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
    }
    let expected: Vec<ListedChat> = storage
        .load_chats()
        .unwrap()
        .into_iter()
        .map(|chat| ListedChat {
            message_count: chat.messages.as_ref().unwrap().len() as i64,
            chat: Chat {
                messages: None,
                ..chat
            },
            failed: false,
        })
        .collect();
    let listed = storage.list_chats().unwrap();
    assert_eq!(listed, expected);
    let longest = listed
        .iter()
        .find(|one| one.chat.id.as_deref() == Some("b"));
    let shown = serde_json::to_value(longest.unwrap()).unwrap();
    assert_eq!(shown["messageCount"], json!(3));
    assert_eq!(shown["messages"], Value::Null);
}
