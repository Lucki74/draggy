use super::*;
use crate::permissions::PermissionMode;

#[test]
fn a_parent_stop_reaches_every_child_and_a_child_stop_stays_put() {
    let parent = CancelSignal::new();
    let child = parent.child();
    let sibling = parent.child();
    let grandchild = child.child();
    child.abort();
    assert!(child.is_aborted() && grandchild.is_aborted());
    assert!(!parent.is_aborted() && !sibling.is_aborted());
    parent.abort();
    assert!(sibling.is_aborted());
    assert!(parent.child().is_aborted());
}

fn counter() -> impl FnMut() -> String {
    let mut next = 0;
    move || {
        next += 1;
        format!("id-{next}")
    }
}

fn manager_on(model: Option<&str>) -> TaskManager {
    let mut manager = TaskManager::new("default");
    let view = HostView {
        model: model.map(str::to_string),
        ..HostView::default()
    };
    manager.configure(view, 0.0, &mut counter());
    manager
}

fn say(
    manager: &mut TaskManager,
    chat: &str,
    text: &str,
    ids: &mut dyn FnMut() -> String,
) -> Option<Turn> {
    let send = Outgoing {
        content: text.to_string(),
        title: "t".to_string(),
        ..Outgoing::default()
    };
    manager.send(chat, send, 1.0, ids);
    manager.take_effects().turns.pop()
}

#[test]
fn a_turn_hears_the_mode_of_its_own_project_and_a_routine_keeps_its_own() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    let show = |manager: &mut TaskManager, project: &str, mode| {
        let view = HostView {
            workspace_id: project.to_string(),
            permission_mode: mode,
            ..manager.view().clone()
        };
        manager.configure(view, 0.0, &mut counter());
    };
    show(&mut manager, "default", PermissionMode::Auto);
    say(&mut manager, "a", "one", &mut ids);
    show(&mut manager, "other", PermissionMode::Plan);
    assert_eq!(manager.project_mode("a"), Some(PermissionMode::Auto));
    show(&mut manager, "default", PermissionMode::Ask);
    assert_eq!(manager.project_mode("a"), Some(PermissionMode::Ask));

    let own = ChatContext {
        permission_mode: Some(PermissionMode::Auto),
        ..ChatContext::default()
    };
    manager.set_chat_context("a", Some(own));
    assert_eq!(manager.project_mode("a"), None);
}

#[test]
fn configure_updates_off_screen_project_modes_and_respects_fixed_context() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    let view = HostView {
        workspace_id: "p1".to_string(),
        permission_mode: PermissionMode::Auto,
        project_modes: [("p1".to_string(), PermissionMode::Auto)].into(),
        ..manager.view().clone()
    };
    manager.configure(view, 0.0, &mut counter());
    say(&mut manager, "desk", "one", &mut ids);
    manager.set_chat_context(
        "phone",
        Some(ChatContext {
            workspace_id: Some("p1".to_string()),
            permission_mode: Some(PermissionMode::Auto),
            follows_project_mode: true,
            ..ChatContext::default()
        }),
    );
    say(&mut manager, "phone", "two", &mut ids);
    manager.set_chat_context(
        "routine",
        Some(ChatContext {
            workspace_id: Some("p1".to_string()),
            permission_mode: Some(PermissionMode::Auto),
            ..ChatContext::default()
        }),
    );
    say(&mut manager, "routine", "three", &mut ids);

    let tightened = HostView {
        workspace_id: "p2".to_string(),
        permission_mode: PermissionMode::Plan,
        project_modes: [("p1".to_string(), PermissionMode::Ask)].into(),
        ..manager.view().clone()
    };
    manager.configure(tightened, 0.0, &mut counter());

    assert_eq!(manager.project_mode("desk"), Some(PermissionMode::Ask));
    assert_eq!(manager.project_mode("phone"), Some(PermissionMode::Ask));
    assert_eq!(manager.project_mode("routine"), None);
}

#[test]
fn a_turn_without_a_model_starts_nothing() {
    let mut manager = manager_on(None);
    let mut ids = counter();
    assert!(say(&mut manager, "chat-1", "hello", &mut ids).is_none());
    assert!(manager.session("chat-1").is_some());
    assert!(manager.running().is_empty());
}

#[test]
fn a_replacing_turn_keeps_its_place_in_the_running_list() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    say(&mut manager, "a", "one", &mut ids);
    say(&mut manager, "b", "two", &mut ids);
    say(&mut manager, "a", "again", &mut ids);
    assert_eq!(manager.running(), vec!["a".to_string(), "b".to_string()]);
}

#[test]
fn a_superseded_turn_does_not_end_the_chat_generation() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    let first = say(&mut manager, "a", "one", &mut ids).expect("turn");
    let second = say(&mut manager, "a", "two", &mut ids).expect("turn");
    assert!(first.signal.is_aborted());

    manager.finish_turn(&first, TurnOutcome::Aborted, &|_, _| None, 2.0, &mut ids);
    assert!(manager.take_effects().ended.is_empty());
    assert!(manager.is_running("a"));

    manager.finish_turn(&second, TurnOutcome::Aborted, &|_, _| None, 2.0, &mut ids);
    assert!(!manager.is_running("a"));
}

#[test]
fn a_stopped_chat_refuses_its_waiting_calls_and_keeps_others() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    say(&mut manager, "a", "one", &mut ids);
    say(&mut manager, "b", "two", &mut ids);
    manager.request_approval("a", "x");
    manager.request_approval("b", "y");

    manager.stop("a", 1.0, &mut ids);
    let refused = manager.take_effects().refused;
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].answer, "no");
    assert!(manager.answer_approval("y", "once").is_some());
}

#[test]
fn a_compaction_gate_says_busy_while_generating() {
    let mut manager = manager_on(Some("m"));
    let mut ids = counter();
    say(&mut manager, "a", "one", &mut ids);
    assert_eq!(manager.compact_gate("a"), CompactGate::Busy);
    assert_eq!(manager.compact_gate("missing"), CompactGate::Nothing);
}

#[test]
fn a_measurement_names_the_model_count_and_last_message() {
    let messages = vec![Message {
        id: "m".to_string(),
        role: "user".to_string(),
        content: "hi".to_string(),
        attachments: Some(vec![Attachment {
            name: "a.txt".to_string(),
            kind: "text/plain".to_string(),
            content: "xyz".to_string(),
        }]),
        ..Message::default()
    }];
    assert_eq!(measured_for("q", &messages), "q\n1\nuser\nhi\na.txt:3");
}
