use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::net::TcpListener;

use draggy_storage::secrets::{SecretStore, WindowsVault, key_file, read_saved_keys};
use serde_json::json;

use super::*;

const MACHINE: &str = "test-machine";

fn options(args: &[&str]) -> Options {
    let args: Vec<String> = ["acp"]
        .iter()
        .chain(args)
        .map(|arg| (*arg).to_owned())
        .collect();
    match crate::parse_args(&args) {
        Ok(crate::Command::Acp(options)) => *options,
        Err(error) => panic!("{error}"),
        Ok(_) => panic!("expected acp"),
    }
}

/// A data folder as the app leaves it, written with the app's own storage and keystore.
struct Data {
    dir: tempfile::TempDir,
}

impl Data {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("temp dir"),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn value(&self, key: &str, value: &Value) -> &Self {
        draggy_storage::Storage::open(self.path())
            .expect("storage")
            .set_value(key, &value.to_string())
            .expect("saved");
        self
    }

    fn key(&self, owner: &str, key: &str) -> &Self {
        let secret = key_file::load_or_create_for(self.path(), MACHINE).expect("key");
        let mut store = SecretStore::new(self.path(), WindowsVault::new(secret));
        let fields = json!({"apiKey": key})
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert!(store.set(owner, &fields));
        self
    }

    fn file(&self, name: &str, value: &Value) -> &Self {
        let path = self.path().join(name);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, value.to_string()).expect("written");
        self
    }

    fn keys(&self) -> Result<SavedKeys, ReadOnlyError> {
        let secret = key_file::load_for(self.path(), MACHINE)?;
        read_saved_keys(self.path(), WindowsVault::new(secret))
    }
}

/// Runs `connect` with this environment and API answer; the app's process is alive when `alive` says so.
struct Run<'a> {
    env: Vec<(&'a str, &'a str)>,
    listing: Listing,
    alive: bool,
    keys_opened: Cell<u32>,
    asked: RefCell<Vec<(String, String)>>,
}

impl<'a> Run<'a> {
    fn new() -> Self {
        Self {
            env: Vec::new(),
            listing: Listing::Unreachable,
            alive: false,
            keys_opened: Cell::new(0),
            asked: RefCell::new(Vec::new()),
        }
    }

    fn env(mut self, name: &'a str, value: &'a str) -> Self {
        self.env.push((name, value));
        self
    }

    fn listing(mut self, listing: Listing) -> Self {
        self.listing = listing;
        self
    }

    fn alive(mut self) -> Self {
        self.alive = true;
        self
    }

    fn connect(&self, data: &Data, args: &[&str]) -> Result<Connected, String> {
        self.choose(data, args).map_err(|error| error.to_string())
    }

    fn refuse(&self, data: &Data, args: &[&str]) -> ConnectError {
        self.choose(data, args).err().expect("refused")
    }

    fn choose(&self, data: &Data, args: &[&str]) -> Result<Connected, ConnectError> {
        let env = |name: &str| {
            self.env
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        };
        let keys = || {
            self.keys_opened.set(self.keys_opened.get() + 1);
            data.keys()
        };
        let alive = |pid: u32| self.alive && pid == 77;
        let models = |base: &str, key: &str| {
            self.asked
                .borrow_mut()
                .push((base.to_owned(), key.to_owned()));
            self.listing.clone()
        };
        connect(
            &options(args),
            &Catalog::bundled(),
            &Sources {
                env: &env,
                data: Some(data.path()),
                keys: &keys,
                alive: &alive,
                models: &models,
            },
        )
    }
}

fn listed(models: &[(&str, &str)]) -> Listing {
    Listing::Models(
        models
            .iter()
            .map(|(id, owner)| Listed {
                id: (*id).to_owned(),
                owned_by: (*owner).to_owned(),
            })
            .collect(),
    )
}

fn api_on(data: &Data) {
    data.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}))
        .key(API_KEY_OWNER, "local-key");
}

fn running(data: &Data) {
    data.file(
        "logs/session.json",
        &json!({"id": "s", "pid": 77, "clean": false}),
    );
}

#[test]
fn the_running_apps_local_api_is_the_default_and_its_agent_model_is_skipped() {
    let data = Data::new();
    api_on(&data);
    let run = Run::new().listing(listed(&[
        ("draggy-agent", "draggy"),
        ("gpt-x", "openai"),
        ("qwen", "local"),
    ]));
    let connected = run.connect(&data, &[]).expect("connected");
    assert_eq!(connected.model, "qwen");
    assert_eq!(connected.models, ["qwen", "gpt-x"]);
    assert_eq!(connected.provider, "draggy-app");
    assert_eq!(connected.target.protocol, "openai");
    let connection = &connected.target.connection;
    assert_eq!(connection.base_url, "http://127.0.0.1:4242/v1");
    assert_eq!(connection.api_key, "local-key");
    assert_eq!(connection.instance_id.as_deref(), Some("draggy-app"));
    assert_eq!(
        *run.asked.borrow(),
        [(
            "http://127.0.0.1:4242/v1".to_owned(),
            "local-key".to_owned()
        )]
    );

    let provider_only =
        Run::new().listing(listed(&[("draggy-agent", "draggy"), ("gpt-x", "openai")]));
    assert_eq!(
        provider_only.connect(&data, &[]).expect("connected").model,
        "gpt-x"
    );
    let agent_only = Run::new().listing(listed(&[("draggy-agent", "draggy")]));
    assert_eq!(
        agent_only.connect(&data, &[]).err().as_deref(),
        Some(NO_APP_MODEL)
    );
}

#[test]
fn the_model_comes_from_the_flag_then_the_environment_then_the_apps_default() {
    let data = Data::new();
    data.value(
        API_SETTINGS,
        &json!({"enabled": true, "port": 4242, "defaultModel": "chosen"}),
    )
    .key(API_KEY_OWNER, "local-key");
    let listing = listed(&[("qwen", "local")]);
    let run = Run::new().listing(listing.clone());
    assert_eq!(run.connect(&data, &[]).expect("connected").model, "chosen");
    let run = Run::new()
        .listing(listing.clone())
        .env("DRAGGY_MODEL", "from-env");
    assert_eq!(
        run.connect(&data, &[]).expect("connected").model,
        "from-env"
    );
    assert_eq!(
        run.connect(&data, &["-m", "flag"])
            .expect("connected")
            .model,
        "flag"
    );
    assert_eq!(
        run.connect(&data, &["-p", "app"]).expect("connected").model,
        "from-env"
    );
}

#[test]
fn a_port_outside_the_user_range_is_the_apps_default() {
    let data = Data::new();
    data.value(API_SETTINGS, &json!({"enabled": true, "port": 80}))
        .key(API_KEY_OWNER, "local-key");
    let run = Run::new().listing(listed(&[("qwen", "local")]));
    let connected = run.connect(&data, &[]).expect("connected");
    assert_eq!(
        connected.target.connection.base_url,
        "http://127.0.0.1:11500/v1"
    );
}

#[test]
fn a_refused_local_key_and_an_unreadable_keystore_say_which() {
    let data = Data::new();
    api_on(&data);
    let rejected = Run::new().listing(Listing::Rejected);
    assert_eq!(
        rejected.connect(&data, &[]).err().as_deref(),
        Some(KEY_REJECTED)
    );

    let no_key = Data::new();
    no_key.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}));
    let error = rejected.connect(&no_key, &[]).err().expect("refused");
    assert!(error.contains("none is saved"), "{error}");
    assert_eq!(
        rejected.asked.borrow().last().map(|(_, key)| key.as_str()),
        Some("")
    );

    let damaged = Data::new();
    api_on(&damaged);
    std::fs::write(damaged.path().join("secrets.bin"), b"damaged").expect("written");
    let error = rejected.connect(&damaged, &[]).err().expect("refused");
    assert!(error.contains("could not be read"), "{error}");
    assert!(!error.contains("local-key"), "{error}");
}

#[test]
fn an_app_that_is_not_listening_is_not_running_unless_its_process_is_there() {
    let data = Data::new();
    api_on(&data);
    let gone = Run::new();
    assert_eq!(gone.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
    running(&data);
    assert_eq!(gone.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
    let error = Run::new()
        .alive()
        .connect(&data, &[])
        .err()
        .expect("refused");
    assert!(
        error.contains("did not answer at http://127.0.0.1:4242/v1"),
        "{error}"
    );

    // Without a key the API is still asked, so an app that is gone reads as gone, not as a keystore fault.
    let keyless = Data::new();
    keyless.value(API_SETTINGS, &json!({"enabled": true, "port": 4242}));
    assert_eq!(
        gone.connect(&keyless, &[]).err().as_deref(),
        Some(NOT_RUNNING)
    );
}

#[test]
fn a_running_app_with_its_api_off_says_where_to_turn_it_on() {
    let data = Data::new();
    let run = Run::new().alive();
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
    running(&data);
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(API_OFF));
    data.value(API_SETTINGS, &json!({"enabled": false, "port": 4242}));
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(API_OFF));
    assert!(!API_OFF.contains(['\u{2013}', '\u{2014}']));

    // A marker left by a run that crashed names a process that is gone.
    assert_eq!(
        Run::new().connect(&data, &[]).err().as_deref(),
        Some(NOT_RUNNING)
    );
    data.file(
        "logs/session.json",
        &json!({"id": "s", "pid": 77, "clean": true}),
    );
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
    data.file(
        "logs/session.json",
        &json!({"id": "s", "pid": 0, "clean": false}),
    );
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NOT_RUNNING));
    assert_eq!(run.keys_opened.get(), 0);
}

#[test]
fn acp_json_names_the_provider_and_the_flags_win_over_it() {
    let data = Data::new();
    data.file(
        "acp.json",
        &json!({"provider": "openai", "model": "gpt-4.1", "baseUrl": "http://proxy.test/v1"}),
    );
    let run = Run::new().env("OPENAI_API_KEY", "sk-env");
    let connected = run.connect(&data, &[]).expect("connected");
    assert_eq!(connected.provider, "openai");
    assert_eq!(connected.model, "gpt-4.1");
    assert_eq!(connected.target.connection.base_url, "http://proxy.test/v1");
    assert_eq!(connected.target.connection.api_key, "sk-env");

    let flags = run
        .connect(
            &data,
            &["-m", "gpt-5", "--base-url", "http://other.test/v1"],
        )
        .expect("connected");
    assert_eq!(flags.model, "gpt-5");
    let catalog = Catalog::bundled();
    let defaults = &catalog.find("openai").expect("openai").default_models;
    assert_eq!(flags.models[0], "gpt-5");
    assert!(defaults.iter().all(|model| flags.models.contains(model)));
    let once: std::collections::HashSet<&String> = flags.models.iter().collect();
    assert_eq!(once.len(), flags.models.len(), "{:?}", flags.models);
    assert_eq!(flags.target.connection.base_url, "http://other.test/v1");
    let provider = run
        .connect(&data, &["-p", "ollama", "-m", "llama3"])
        .expect("connected");
    assert_eq!(provider.provider, "ollama");
    assert_eq!(run.asked.borrow().len(), 0);

    data.file("acp.json", &json!({"provider": "app", "model": "qwen"}));
    api_on(&data);
    let app = Run::new().listing(listed(&[("other", "local")]));
    let connected = app.connect(&data, &[]).expect("connected");
    assert_eq!(connected.provider, "draggy-app");
    assert_eq!(connected.model, "qwen");

    data.file("acp.json", &json!({"provider": "openai"}));
    assert_eq!(run.connect(&data, &[]).err().as_deref(), Some(NO_MODEL));
    std::fs::write(data.path().join("acp.json"), "{").expect("written");
    let error = run.connect(&data, &[]).err().expect("refused");
    assert!(error.contains("acp.json is not valid"), "{error}");
}

#[test]
fn a_key_in_the_environment_leaves_the_saved_keys_unopened() {
    let data = Data::new();
    data.key("provider:openai", "sk-saved");
    std::fs::write(data.path().join("secrets.bin"), b"damaged").expect("written");
    for (name, value) in [("OPENAI_API_KEY", " sk-env "), ("DRAGGY_API_KEY", "sk-env")] {
        let run = Run::new().env(name, value);
        let connected = run
            .connect(&data, &["-p", "openai", "-m", "gpt"])
            .expect("connected");
        assert_eq!(connected.target.connection.api_key, "sk-env");
        assert_eq!(run.keys_opened.get(), 0);
    }
    let run = Run::new().env("OPENAI_API_KEY", " ");
    let error = run
        .connect(&data, &["-p", "openai", "-m", "gpt"])
        .err()
        .expect("refused");
    assert!(error.contains("could not read saved keys"), "{error}");
    assert_eq!(run.keys_opened.get(), 1);
}

#[test]
fn a_saved_key_follows_the_active_slot_then_any_other() {
    let data = Data::new();
    let instance = |active: Option<&str>| {
        let mut instance = json!({
            "id": "openai", "type": "openai", "label": "OpenAI", "enabled": true,
            "extraKeys": [{"id": "k2", "label": "Work"}, {"id": "k3", "label": "Home"}],
        });
        if let Some(active) = active {
            instance["activeKey"] = json!(active);
        }
        json!({"instances": [instance]})
    };
    data.key("provider:openai", "first")
        .key("provider:openai#k2", "second");
    let run = Run::new();
    let key = |active: Option<&str>| {
        data.value("providers", &instance(active));
        run.connect(&data, &["-p", "openai", "-m", "gpt"])
            .expect("connected")
            .target
            .connection
            .api_key
    };
    assert_eq!(key(None), "first");
    assert_eq!(key(Some("default")), "first");
    assert_eq!(key(Some("k2")), "second");
    assert_eq!(key(Some("k3")), "first");
}

#[test]
fn an_added_provider_brings_its_address_and_headers() {
    let data = Data::new();
    data.value(
        "providers",
        &json!({"instances": [
            {"id": "custom-off", "type": "custom", "label": "Off", "enabled": false,
             "baseUrl": "http://off.test/v1"},
            {"id": "custom-2", "type": "custom", "label": "Team", "enabled": true,
             "baseUrl": "http://10.0.0.5:8000/v1/", "headers": {"X-Team": "a"}},
        ]}),
    )
    .key("provider:custom-2", "team-key");
    let run = Run::new();
    let by_id = run
        .connect(&data, &["-p", "custom-2", "-m", "m"])
        .expect("connected");
    assert_eq!(by_id.provider, "custom-2");
    let connection = &by_id.target.connection;
    assert_eq!(connection.base_url, "http://10.0.0.5:8000/v1");
    assert_eq!(connection.api_key, "team-key");
    assert_eq!(
        connection.headers.get("X-Team").map(String::as_str),
        Some("a")
    );
    let by_type = run
        .connect(&data, &["-p", "custom", "-m", "m"])
        .expect("connected");
    assert_eq!(by_type.provider, "custom-2");
    let flag = run
        .connect(
            &data,
            &[
                "-p",
                "custom-off",
                "-m",
                "m",
                "--base-url",
                "http://flag.test/v1",
            ],
        )
        .expect("connected");
    assert_eq!(flag.target.connection.base_url, "http://flag.test/v1");
}

#[test]
fn without_an_added_provider_the_key_saved_under_its_name_is_read() {
    let data = Data::new();
    data.key("provider:anthropic", "sk-ant");
    let connected = Run::new()
        .connect(&data, &["-p", "anthropic", "-m", "claude"])
        .expect("connected");
    assert_eq!(connected.target.connection.api_key, "sk-ant");
    assert_eq!(connected.key_variable, "ANTHROPIC_API_KEY");
}

#[test]
fn a_missing_key_names_both_variables_and_the_app() {
    let empty = Data::new();
    let error = Run::new()
        .connect(&empty, &["-p", "openai", "-m", "gpt"])
        .err()
        .expect("refused");
    assert_eq!(
        error,
        "No API key for `openai`. Set DRAGGY_API_KEY or OPENAI_API_KEY, or save one in the Draggy app."
    );
    let other = Data::new();
    other.key("provider:anthropic", "sk-ant");
    let error = Run::new()
        .connect(&other, &["-p", "openai", "-m", "gpt"])
        .err()
        .expect("refused");
    assert!(error.contains("save one in the Draggy app"), "{error}");
}

#[test]
fn local_providers_need_no_key_and_account_providers_are_refused() {
    let data = Data::new();
    std::fs::write(data.path().join("secrets.bin"), b"damaged").expect("written");
    let run = Run::new();
    assert!(run.connect(&data, &["-p", "ollama", "-m", "m"]).is_ok());
    let account = run
        .connect(&data, &["-p", "claude", "-m", "m"])
        .err()
        .expect("refused");
    assert!(account.contains("signs in through the app"), "{account}");
    let unknown = run
        .connect(&data, &["-p", "nope", "-m", "m"])
        .err()
        .expect("refused");
    assert!(unknown.contains("Unknown provider"), "{unknown}");
    let custom = run
        .connect(&data, &["-p", "custom", "-m", "m"])
        .err()
        .expect("refused");
    assert!(custom.contains("--base-url"), "{custom}");
    assert_eq!(
        run.connect(&data, &["-p", "ollama"]).err().as_deref(),
        Some(NO_MODEL)
    );
    let stray = run
        .connect(&data, &["--base-url", "http://x.test/v1"])
        .err()
        .expect("refused");
    assert!(stray.contains("--base-url needs --provider"), "{stray}");
}

#[test]
fn a_missing_data_folder_stays_missing() {
    let root = tempfile::tempdir().expect("temp dir");
    let data = root.path().join("Draggy");
    let env = |_: &str| None;
    let keys = || draggy_storage::secrets::open_saved_keys(&data);
    let alive = |_: u32| true;
    let models = |_: &str, _: &str| Listing::Unreachable;
    let sources = Sources {
        env: &env,
        data: Some(&data),
        keys: &keys,
        alive: &alive,
        models: &models,
    };
    for args in [&[][..], &["-p", "openai", "-m", "gpt"], &["-p", "app"]] {
        assert!(connect(&options(args), &Catalog::bundled(), &sources).is_err());
    }
    assert!(!data.exists());
}

fn needs_setup(error: &ConnectError) -> bool {
    matches!(error, ConnectError::AuthRequired(_))
}

#[test]
fn what_setup_can_fix_asks_for_auth_and_mistakes_are_usage_errors() {
    let empty = Data::new();
    let run = Run::new();
    for (data, args) in [(&empty, &[][..]), (&empty, &["-p", "openai", "-m", "gpt"])] {
        let error = run.refuse(data, args);
        assert!(needs_setup(&error), "{args:?}: {error:?}");
    }
    running(&empty);
    assert_eq!(
        Run::new().alive().refuse(&empty, &[]),
        ConnectError::AuthRequired(API_OFF.to_owned())
    );

    let api = Data::new();
    api_on(&api);
    for listing in [
        Listing::Rejected,
        Listing::Unreachable,
        listed(&[("draggy-agent", "draggy")]),
    ] {
        let error = Run::new().listing(listing.clone()).refuse(&api, &[]);
        assert!(needs_setup(&error), "{listing:?}: {error:?}");
    }
    running(&api);
    let error = Run::new().alive().refuse(&api, &[]);
    assert!(needs_setup(&error), "{error:?}");
    let damaged = Data::new();
    std::fs::write(damaged.path().join("secrets.bin"), b"damaged").expect("written");
    let error = run.refuse(&damaged, &["-p", "openai", "-m", "gpt"]);
    assert!(needs_setup(&error), "{error:?}");

    let failed = Run::new().listing(Listing::Failed("HTTP 500".to_owned()));
    assert!(!needs_setup(&failed.refuse(&api, &[])));
    for args in [
        &["-p", "nope", "-m", "m"][..],
        &["-p", "claude", "-m", "m"],
        &["-p", "custom", "-m", "m"],
        &["-p", "ollama"],
        &["--base-url", "http://x.test/v1"],
    ] {
        let error = run.refuse(&empty, args);
        assert!(!needs_setup(&error), "{args:?}: {error:?}");
    }
    std::fs::write(empty.path().join(CONFIG_FILE), "{").expect("written");
    let error = run.refuse(&empty, &[]);
    assert!(!needs_setup(&error), "{error:?}");
    assert!(
        error.to_string().contains("acp.json is not valid"),
        "{error}"
    );
}

#[test]
fn a_key_saved_for_its_owner_is_the_key_the_session_reads() {
    let catalog = Catalog::bundled();
    let data = Data::new();
    assert_eq!(
        key_owner(Some(data.path()), &catalog, "anthropic"),
        "provider:anthropic"
    );
    assert_eq!(key_owner(None, &catalog, "openai"), "provider:openai");
    data.value(
        "providers",
        &json!({"instances": [
            {"id": "openai-2", "type": "openai", "label": "Work", "enabled": true,
             "activeKey": "k2", "extraKeys": [{"id": "k2", "label": "Work"}]},
            {"id": "custom-3", "type": "custom", "label": "Team", "enabled": true,
             "baseUrl": "http://10.0.0.5:8000/v1"},
        ]}),
    );
    for (provider, owner) in [
        ("openai", "provider:openai-2#k2"),
        ("custom", "provider:custom-3"),
        ("custom-3", "provider:custom-3"),
        ("anthropic", "provider:anthropic"),
    ] {
        assert_eq!(key_owner(Some(data.path()), &catalog, provider), owner);
        data.key(owner, &format!("sk-{provider}"));
        let model = ["-p", provider, "-m", "m"];
        let connected = Run::new().connect(&data, &model).expect("connected");
        assert_eq!(
            connected.target.connection.api_key,
            format!("sk-{provider}")
        );
    }
}

#[test]
fn the_saved_config_writes_only_what_it_holds() {
    let app = SavedConfig {
        provider: Some(APP.to_owned()),
        ..SavedConfig::default()
    };
    assert_eq!(
        serde_json::to_value(&app).expect("json"),
        json!({"provider": "app"})
    );
    let custom = SavedConfig {
        provider: Some("custom".to_owned()),
        model: Some("m".to_owned()),
        base_url: Some("http://x.test/v1".to_owned()),
    };
    let text = serde_json::to_string(&custom).expect("json");
    assert_eq!(
        text,
        r#"{"provider":"custom","model":"m","baseUrl":"http://x.test/v1"}"#
    );
    assert_eq!(
        serde_json::from_str::<SavedConfig>(&text).expect("read"),
        custom
    );
}

/// One HTTP answer on 127.0.0.1, keeping the request's head.
fn answer_once(status: u16, body: &str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}/v1", listener.local_addr().expect("address"));
    let body = body.to_owned();
    let served = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().expect("accept");
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && socket.read(&mut byte).unwrap_or(0) == 1 {
            head.push(byte[0]);
        }
        let reply = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(reply.as_bytes());
        String::from_utf8_lossy(&head).into_owned()
    });
    (base, served)
}

#[test]
fn the_model_list_is_read_with_the_key() {
    let models = json!({"object": "list", "data": [
        {"id": "qwen", "object": "model", "owned_by": "local"},
        {"id": "draggy-agent", "object": "model", "owned_by": "draggy"},
    ]});
    let (base, served) = answer_once(200, &models.to_string());
    assert_eq!(
        list_models(&base, "local-key"),
        listed(&[("qwen", "local"), ("draggy-agent", "draggy")])
    );
    let head = served.join().expect("served").to_lowercase();
    assert!(head.starts_with("get /v1/models "), "{head}");
    assert!(head.contains("authorization: bearer local-key"), "{head}");

    let (base, _) = answer_once(401, "{}");
    assert_eq!(list_models(&base, "wrong"), Listing::Rejected);
    let (base, _) = answer_once(403, "{}");
    assert_eq!(list_models(&base, "wrong"), Listing::Rejected);
    let (base, _) = answer_once(503, "{}");
    assert_eq!(
        list_models(&base, "k"),
        Listing::Failed("HTTP 503".to_owned())
    );

    let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}/v1", closed.local_addr().expect("address"));
    drop(closed);
    assert_eq!(list_models(&base, "k"), Listing::Unreachable);
}
