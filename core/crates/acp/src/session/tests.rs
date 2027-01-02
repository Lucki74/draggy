use super::*;

/// The file and command tools, as a turn that may run commands offers them.
fn shared_specs() -> Vec<ToolSpec> {
    [
        include_str!("../../../../../shared/tools/files.json"),
        include_str!("../../../../../shared/tools/commands.json"),
    ]
    .into_iter()
    .flat_map(draggy_agent_tools::parse_specs)
    .collect()
}

#[test]
fn acp_keeps_the_never_allow_rules_for_every_project() {
    let settings = serde_json::json!({"permissionRules":[
        {"id":"a","effect":"deny","kind":"command","value":"curl"},
        {"id":"b","effect":"allow","kind":"command","value":"npm"},
        {"id":"c","effect":"deny","kind":"command","value":"wget","workspaceId":"w1"},
        {"id":"d","effect":"deny","kind":"path","value":"secret"},
        {"id":"e","effect":"deny","kind":"path","value":"/etc"},
        {"id":"f","effect":"deny","kind":"path","value":"*.key, .env"}
    ]});
    let rules = rules_from_settings(&settings, Path::new("/p"));
    let kept: Vec<(&str, String)> = rules
        .iter()
        .map(|rule| (rule.id.as_str(), rule.value.clone()))
        .collect();
    assert_eq!(
        kept,
        vec![
            ("a", "curl".to_owned()),
            ("d", "/p/secret".to_owned()),
            ("e", "/etc".to_owned()),
            ("e", "/p/etc".to_owned()),
            ("f", "/p/**/*.key, .env".to_owned()),
            ("f", "/p/**/*.key".to_owned()),
            ("f", "/p/.env".to_owned()),
        ]
    );
}

fn first_turn(mode: PermissionMode) -> Turn {
    Turn {
        session_id: "s".to_owned(),
        history: Vec::new(),
        compaction: None,
        prompt: message("user", "hi", 0),
        model: "q".to_owned(),
        mode,
        grants: Vec::new(),
    }
}

#[test]
fn only_commands_outside_the_vm_ask_each_time() {
    let args: Vec<String> = ["acp", "-m", "q", "--mode", "yolo"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
        panic!("expected acp");
    };
    for (in_vm, asks) in [(false, true), (true, false)] {
        let request = turn_request(
            &options,
            "@p/q",
            true,
            &shared_specs(),
            Vec::new(),
            Path::new("/p"),
            &first_turn(options.mode),
            Vec::new(),
            in_vm.then_some(&[][..]),
        );
        let permission = request.permission.expect("a permission");
        assert_eq!(
            permission.mode,
            draggy_agent::permissions::PermissionMode::Auto
        );
        assert_eq!(permission.host_commands, asks, "in VM {in_vm}");
    }
}

#[test]
fn web_access_is_on_only_when_search_web_is_offered() {
    let args: Vec<String> = ["acp", "-m", "q"].into_iter().map(str::to_owned).collect();
    let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
        panic!("expected acp");
    };
    let web = draggy_agent_tools::parse_specs(include_str!("../../../../../shared/tools/web.json"));
    let read_only: Vec<ToolSpec> = web
        .iter()
        .filter(|spec| spec.name() == "read_url")
        .cloned()
        .collect();
    for (offered, mode) in [(web, WebMode::On), (read_only, WebMode::Off)] {
        let request = turn_request(
            &options,
            "@p/q",
            true,
            &offered,
            Vec::new(),
            Path::new("/p"),
            &first_turn(options.mode),
            Vec::new(),
            None,
        );
        assert_eq!(request.settings.web_mode, mode);
    }
}

#[test]
fn only_commands_in_the_vm_follow_the_network_flag() {
    for (network, in_vm, told) in [
        (true, true, true),
        (false, true, false),
        (true, false, false),
    ] {
        let mut args = vec!["acp", "-m", "q"];
        if network {
            args.push("--network");
        }
        let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
        let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
            panic!("expected acp");
        };
        let request = turn_request(
            &options,
            "@p/q",
            true,
            &shared_specs(),
            Vec::new(),
            Path::new("/p"),
            &first_turn(options.mode),
            Vec::new(),
            in_vm.then_some(&[][..]),
        );
        assert_eq!(
            request.environment.sandbox_network, told,
            "network {network}, in VM {in_vm}"
        );
    }
}

#[test]
fn on_macos_the_prompt_says_where_commands_run_as_the_app_does() {
    use draggy_agent::prompts::{PromptMode, PromptTool, SystemPromptInput, build_system_prompt};
    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/agent/prompts.json"
    ))
    .expect("the prompt fixtures parse");
    let app = fixtures["cases"]
        .as_array()
        .and_then(|cases| {
            cases
                .iter()
                .find(|case| case["input"]["environment"]["commandSandbox"] == "mac")
        })
        .and_then(|case| case["expected"].as_str())
        .expect("a mac case");
    let args: Vec<String> = ["acp", "-m", "q"].into_iter().map(str::to_owned).collect();
    let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
        panic!("expected acp");
    };
    let request = turn_request(
        &options,
        "@p/q",
        true,
        &shared_specs(),
        Vec::new(),
        Path::new("/p"),
        &first_turn(options.mode),
        Vec::new(),
        None,
    );
    let mut environment = request.environment;
    environment.command_sandbox = Some(command_place(false, true));
    let prompt = build_system_prompt(&SystemPromptInput {
        settings: &request.settings,
        mode: PromptMode {
            native_tools: true,
            native_thinking: false,
            profile: Some(PromptProfile::Full),
            scene_example: false,
            no_limits: false,
        },
        environment: &environment,
        tools: &[PromptTool {
            name: "run_command".to_owned(),
            group: "shell".to_owned(),
            usage: String::new(),
            required: Vec::new(),
        }],
        date: "",
        memory: None,
        auto_memory: None,
        skills: &[],
        model: None,
        cloud: None,
    });
    let note = prompt
        .split("\n\n")
        .find(|part| part.starts_with("Environment: macOS"))
        .expect("the CLI names the Mac");
    assert!(app.contains(note), "{note}");
    assert_eq!(command_place(true, true), CommandSandbox::Vm);
    assert_eq!(command_place(false, false), CommandSandbox::Host);
}

#[test]
fn in_the_vm_the_prompt_names_the_tier_tools_as_the_app_does() {
    use draggy_agent::prompts::{PromptMode, PromptTool, SystemPromptInput, build_system_prompt};
    let fixtures: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/agent/prompts.json"
    ))
    .expect("the prompt fixtures parse");
    let case = fixtures["cases"]
        .as_array()
        .and_then(|cases| {
            cases
                .iter()
                .find(|case| case["input"]["environment"]["sandboxTools"].is_array())
        })
        .expect("a case with the tier's tools");
    let app = case["expected"].as_str().expect("a prompt");
    let tools: Vec<String> = case["input"]["environment"]["sandboxTools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    let args: Vec<String> = ["acp", "-m", "q", "--network"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
        panic!("expected acp");
    };
    let request = turn_request(
        &options,
        "@p/q",
        true,
        &shared_specs(),
        Vec::new(),
        Path::new("/p"),
        &first_turn(options.mode),
        Vec::new(),
        Some(&tools),
    );
    let prompt = build_system_prompt(&SystemPromptInput {
        settings: &request.settings,
        mode: PromptMode {
            native_tools: true,
            native_thinking: false,
            profile: Some(PromptProfile::Full),
            scene_example: false,
            no_limits: false,
        },
        environment: &request.environment,
        tools: &[PromptTool {
            name: "run_command".to_owned(),
            group: "shell".to_owned(),
            usage: String::new(),
            required: Vec::new(),
        }],
        date: "",
        memory: None,
        auto_memory: None,
        skills: &[],
        model: None,
        cloud: None,
    });
    let note = prompt
        .split("\n\n")
        .find(|part| part.starts_with("Commands run in bash in a Debian Linux VM"))
        .expect("the CLI names the VM");
    assert!(note.contains("Pre-installed in the VM"), "{note}");
    assert!(app.contains(note), "{note}");
}

#[test]
fn the_first_stop_wins() {
    let halt = Halt::new();
    assert_eq!(halt.reason(), None);
    halt.stop(Outcome::Timeout);
    halt.stop(Outcome::Cancelled);
    assert_eq!(halt.reason(), Some(Outcome::Timeout));
    assert!(halt.cancel.is_aborted());
}

#[test]
fn the_time_limit_goes_on_after_a_question() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let halt = Arc::new(Halt::new());
    let timed = Arc::clone(&halt);
    let timer = runtime.spawn(async move { timed.stop_after(Duration::from_millis(400)).await });
    halt.while_asking(|| std::thread::sleep(Duration::from_millis(600)));
    assert_eq!(halt.reason(), None);
    runtime.block_on(timer).expect("the timer ends");
    assert_eq!(halt.reason(), Some(Outcome::Timeout));
    assert!(halt.started.elapsed() >= Duration::from_secs(1));
}

#[test]
fn the_date_is_iso() {
    let (date, now) = utc_now();
    assert_eq!(date.len(), 10);
    assert!(date.starts_with("20"));
    assert!(now.ends_with(" UTC"));
}

#[test]
fn supports_vision_follows_catalog_patterns_and_defaults_to_true() {
    assert!(supports_vision(None, "local-model"));
    let catalog = draggy_providers::catalog::Catalog::bundled();
    let entry = catalog.find("deepseek").expect("deepseek catalog entry");
    assert!(!supports_vision(Some(entry), "deepseek-v4-pro"));
    let openai = catalog.find("openai").expect("openai catalog entry");
    assert!(supports_vision(Some(openai), "gpt-4o"));
    assert!(supports_vision(Some(openai), "unlisted-custom-model"));
    assert!(supports_vision(catalog.find("custom"), "mock-model"));
    assert!(supports_vision(
        catalog.find("openrouter"),
        "anthropic/claude-sonnet-4"
    ));
}

#[test]
fn skill_switches_that_cannot_be_read_turn_no_skill_on() {
    let dir = tempfile::tempdir().expect("temp dir");
    assert_eq!(skill_switches(dir.path()), BTreeMap::new());
    let db = draggy_storage::Storage::open(dir.path()).expect("open");
    let all_off = BTreeMap::from([("*".to_owned(), false)]);

    db.set_value("skillsEnabled", r#"{"careful":false}"#)
        .expect("saved");
    let saved = BTreeMap::from([("careful".to_owned(), false)]);
    assert_eq!(skill_switches(dir.path()), saved);

    db.set_value("skillsEnabled", r#"{"careful":fal"#)
        .expect("damaged");
    assert_eq!(skill_switches(dir.path()), all_off);

    drop(db);
    for file in ["draggy.db-wal", "draggy.db-shm"] {
        let _ = std::fs::remove_file(dir.path().join(file));
    }
    std::fs::write(dir.path().join("draggy.db"), "not a database").expect("broken");
    assert_eq!(skill_switches(dir.path()), all_off);
}
