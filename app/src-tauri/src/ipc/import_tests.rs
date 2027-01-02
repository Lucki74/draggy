use super::*;

const SECRET_VALUE: &str = "sk-live-SUPERSECRET123";

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

fn fixture_home() -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("import-home")
        .tempdir()
        .expect("tempdir");
    let home = dir.path();
    write(&home.join(".claude/CLAUDE.md"), "# My rules\nBe brief.\n");
    write(
        &home.join(".claude/skills/Release Notes/SKILL.md"),
        "---\nname: Release Notes\ndescription: Write release notes.\n---\n\nBody.\n",
    );
    write(&home.join(".claude/skills/Release Notes/refs/a.md"), "ref");
    write(
        &home.join(".claude/skills/broken/SKILL.md"),
        "no front matter",
    );
    write(&home.join(".claude/commands/deploy.md"), "Deploy it");
    write(&home.join(".claude/agents/reviewer.md"), "Review it");
    write(
        &home.join(".claude.json"),
        &format!(
            r#"{{"mcpServers":{{
              "github":{{"command":"npx","args":["-y","@modelcontextprotocol/server-github@1.2","--token={SECRET_VALUE}"],
                         "env":{{"GITHUB_PERSONAL_ACCESS_TOKEN":"{SECRET_VALUE}","LOG_LEVEL":"debug"}}}},
              "remote":{{"type":"http","url":"https://mcp.example.com/mcp","headers":{{"Authorization":"Bearer {SECRET_VALUE}"}}}},
              "py":{{"command":"python","args":["server.py"]}}
            }}}}"#
        ),
    );
    write(&home.join(".codex/AGENTS.md"), "Codex rules\n");
    write(
        &home.join(".codex/skills/tidy/SKILL.md"),
        "---\nname: tidy\ndescription: Tidy up.\n---\n\nBody.\n",
    );
    write(
        &home.join(".codex/config.toml"),
        &format!(
            "model = \"gpt\"\n[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"docs-mcp\"] # note\nenv = {{ API_KEY = \"{SECRET_VALUE}\", REGION = \"eu\" }}\n\n[mcp_servers.files]\ncommand = \"cmd\"\nargs = [\n  \"/c\", \"npx\",\n  \"files-mcp\",\n]\n[mcp_servers.files.env]\nROOT = \"C:\\\\data\"\n[mcp_servers.web]\nurl = \"https://web.example.com/mcp\"\nbearer_token_env_var = \"WEB_TOKEN\"\n"
        ),
    );
    dir
}

fn taken(home: &Path) -> Taken {
    Taken {
        skills_root: home.join("draggy-data/skills"),
        mcp_ids: HashSet::new(),
        servers: Map::new(),
    }
}

fn find<'a>(items: &'a [Item], key: &str) -> &'a Item {
    items
        .iter()
        .find(|item| item.key() == key)
        .unwrap_or_else(|| panic!("no {key}"))
}

#[test]
fn scan_lists_both_tools_and_never_exposes_secrets() {
    let dir = fixture_home();
    let items = scan(dir.path(), &taken(dir.path()));
    let keys: Vec<String> = items.iter().map(Item::key).collect();
    for key in [
        "claude:memory:global",
        "claude:skill:release-notes",
        "claude:command:deploy",
        "claude:agent:reviewer",
        "claude:mcp:github",
        "codex:memory:global",
        "codex:skill:tidy",
        "codex:mcp:docs",
        "codex:mcp:files",
        "codex:mcp:web",
    ] {
        assert!(keys.contains(&key.to_owned()), "{key} in {keys:?}");
    }
    assert!(!find(&items, "claude:skill:broken").supported);
    assert!(!find(&items, "claude:command:deploy").supported);
    assert!(!find(&items, "claude:mcp:py").supported);
    let preview = Value::Array(items.iter().map(Item::preview).collect()).to_string();
    assert!(!preview.contains("SUPERSECRET"), "preview leaked a secret");
    assert!(
        !preview.contains("Be brief"),
        "preview leaked file contents"
    );
}

#[test]
fn secret_env_headers_and_args_are_dropped_and_the_server_needs_a_key() {
    let dir = fixture_home();
    let items = scan(dir.path(), &taken(dir.path()));

    let github = find(&items, "claude:mcp:github");
    assert!(github.needs_key);
    let Payload::Mcp(entry) = &github.payload else {
        panic!("mcp")
    };
    assert_eq!(
        entry["package"],
        json!("@modelcontextprotocol/server-github")
    );
    assert_eq!(entry["args"], json!([]));
    assert_eq!(entry["env"], json!({ "LOG_LEVEL": "debug" }));
    assert_eq!(
        entry["envDeclarations"][0]["key"],
        json!("GITHUB_PERSONAL_ACCESS_TOKEN")
    );
    assert!(!entry.to_string().contains("SUPERSECRET"));

    let remote = find(&items, "claude:mcp:remote");
    assert!(remote.needs_key);
    let Payload::Mcp(entry) = &remote.payload else {
        panic!("mcp")
    };
    assert_eq!(entry["url"], json!("https://mcp.example.com/mcp"));
    assert!(!entry.to_string().contains("SUPERSECRET"));
    assert!(entry.get("headers").is_none());

    let docs = find(&items, "codex:mcp:docs");
    let Payload::Mcp(entry) = &docs.payload else {
        panic!("mcp")
    };
    assert!(docs.needs_key);
    assert_eq!(entry["env"], json!({ "REGION": "eu" }));
    assert_eq!(entry["args"], json!([]));

    let web = find(&items, "codex:mcp:web");
    assert!(web.needs_key, "bearer_token_env_var marks a key");

    let files = find(&items, "codex:mcp:files");
    assert!(!files.needs_key);
    let Payload::Mcp(entry) = &files.payload else {
        panic!("mcp")
    };
    assert_eq!(entry["package"], json!("files-mcp"));
    assert_eq!(entry["env"], json!({ "ROOT": "C:\\data" }));
}

#[test]
fn apply_copies_skills_memory_and_servers_and_keeps_secrets_out() {
    let dir = fixture_home();
    let taken = taken(dir.path());
    let items = scan(dir.path(), &taken);
    let requests: Vec<Request> = [
        "claude:skill:release-notes",
        "claude:memory:global",
        "claude:mcp:github",
        "claude:command:deploy",
        "claude:skill:broken",
    ]
    .iter()
    .map(|key| Request {
        key: (*key).to_owned(),
        rename: (*key == "claude:mcp:github").then(|| "gh-imported".to_owned()),
    })
    .collect();
    let mut config = Map::new();
    let done = apply(&items, &requests, &taken.skills_root, &mut config);

    let status = |key: &str| {
        done.outcomes
            .iter()
            .find(|o| o.key == key)
            .map(|o| (o.status, o.reason))
    };
    assert_eq!(
        status("claude:skill:release-notes"),
        Some(("imported", None))
    );
    assert_eq!(status("claude:mcp:github"), Some(("imported", None)));
    assert_eq!(
        status("claude:command:deploy"),
        Some(("skipped", Some("noCommandFolder")))
    );
    assert_eq!(
        status("claude:skill:broken"),
        Some(("skipped", Some("invalid")))
    );
    assert!(taken.skills_root.join("release-notes/SKILL.md").is_file());
    assert!(taken.skills_root.join("release-notes/refs/a.md").is_file());
    assert_eq!(done.memory, vec!["# My rules\nBe brief.".to_owned()]);
    assert!(config["gh-imported"]["needsKey"] == json!(true));
    assert!(!Value::Object(config).to_string().contains("SUPERSECRET"));
}

#[test]
fn a_clash_is_marked_skipped_without_a_rename_and_imported_with_one() {
    let dir = fixture_home();
    let mut taken = taken(dir.path());
    write(&taken.skills_root.join("release-notes/SKILL.md"), "mine");
    taken.mcp_ids.insert("github".to_owned());
    let items = scan(dir.path(), &taken);
    assert!(find(&items, "claude:skill:release-notes").clash);
    assert!(find(&items, "claude:mcp:github").clash);

    let mut config = Map::new();
    config.insert("github".into(), json!({}));
    let ask = |key: &str, rename: Option<&str>| Request {
        key: key.to_owned(),
        rename: rename.map(str::to_owned),
    };
    let first = apply(
        &items,
        &[
            ask("claude:skill:release-notes", None),
            ask("claude:mcp:github", None),
        ],
        &taken.skills_root,
        &mut config,
    );
    assert!(
        first
            .outcomes
            .iter()
            .all(|o| o.status == "skipped" && o.reason == Some("exists"))
    );
    assert_eq!(
        fs::read_to_string(taken.skills_root.join("release-notes/SKILL.md")).expect("kept"),
        "mine"
    );

    let second = apply(
        &items,
        &[
            ask("claude:skill:release-notes", Some("release-notes-2")),
            ask("claude:mcp:github", Some("github-2")),
        ],
        &taken.skills_root,
        &mut config,
    );
    assert!(second.outcomes.iter().all(|o| o.status == "imported"));
    assert!(taken.skills_root.join("release-notes-2/SKILL.md").is_file());
    assert!(config.contains_key("github-2"));
    let bad = apply(
        &items,
        &[ask("claude:skill:release-notes", Some("../evil"))],
        &taken.skills_root,
        &mut config,
    );
    assert_eq!(bad.outcomes[0].reason, Some("badName"));
    assert!(!dir.path().join("draggy-data/evil").exists());
}

#[test]
fn a_missing_home_scans_empty_and_toml_reads_the_subset() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(scan(dir.path(), &taken(dir.path())).is_empty());
    let parsed = toml_lite::parse(
        "a = 1\n[x.\"y z\"]\nk = [\"a\", 'b']\nflag = true\nt = { u = \"v\", w = 2 }\n",
    );
    assert_eq!(parsed["x"]["y z"]["k"], json!(["a", "b"]));
    assert_eq!(parsed["x"]["y z"]["flag"], json!(true));
    assert_eq!(parsed["x"]["y z"]["t"], json!({ "u": "v", "w": 2 }));
    assert_eq!(parsed["a"], json!(1));
}

#[test]
fn secret_names_are_recognised() {
    for name in [
        "API_KEY",
        "github_token",
        "CLIENT_SECRET",
        "DB_PASSWORD",
        "AUTHORIZATION",
        "X-Bearer",
    ] {
        assert!(is_key_name(name), "{name}");
    }
    assert!(!is_key_name("LOG_LEVEL"));
}

#[test]
fn a_server_that_lost_its_arguments_is_offered_again_and_gets_them_back() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(
        &dir.path().join(".claude.json"),
        r#"{"mcpServers":{"Files":{"command":"npx","args":["-y","@x/files","/home/me/notes","--read-only"],"env":{"API_KEY":"k"}}}}"#,
    );
    // The person gave it another id when they imported it, and switched it on with an older version.
    let lost = json!({ "enabled": true, "name": "Files", "package": "@x/files", "env": { "MODE": "mine" }, "arguments": {} });
    let mut taken = taken(dir.path());
    taken.servers = Map::from_iter([("my-files".to_owned(), lost)]);
    taken.mcp_ids = HashSet::from(["my-files".to_owned(), "files".to_owned()]);

    let items = scan(dir.path(), &taken);
    let files = find(&items, "claude:mcp:files");
    assert!(!files.clash);
    assert_eq!(files.preview()["restores"], json!(true));

    let mut config = taken.servers.clone();
    let before = config.clone();
    let ask = [Request {
        key: files.key(),
        rename: None,
    }];
    let done = apply(&items, &ask, &taken.skills_root, &mut config);
    assert_eq!(done.outcomes[0].status, "imported");
    assert_eq!(config, before, "nothing is added");
    let (id, found) = &done.restored[0];
    assert_eq!(id, "my-files");
    assert!(restore(&mut config["my-files"], found));
    let restored = &config["my-files"];
    assert_eq!(restored["args"], json!(["/home/me/notes", "--read-only"]));
    assert_eq!(restored["envDeclarations"][0]["key"], json!("API_KEY"));
    assert_eq!(restored["enabled"], json!(true));
    assert_eq!(restored["env"], json!({ "MODE": "mine" }));

    // It is whole again, so from now on it is just taken.
    taken.servers = config;
    let items = scan(dir.path(), &taken);
    let files = find(&items, "claude:mcp:files");
    assert!(files.clash);
    assert_eq!(files.preview()["restores"], json!(false));
}

/// The text of everything that is logged.
#[derive(Clone, Default)]
struct Logged(std::sync::Arc<std::sync::Mutex<String>>);

impl tracing::field::Visit for Logged {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        let mut log = self.0.lock().expect("log");
        log.push_str(&format!("{field}={value:?}\n"));
    }
}

impl tracing::Subscriber for Logged {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, attributes: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        attributes.record(&mut self.clone());
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut self.clone());
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Imports one server from Claude Code. Gives its preview and what is saved, after a look for the made-up key, which has
/// SUPER in it, in both, in the outcome and in the log.
fn import_server(spec: &Value) -> (Value, Value) {
    let dir = tempfile::tempdir().expect("tempdir");
    let text = json!({ "mcpServers": { "one": spec } }).to_string();
    write(&dir.path().join(".claude.json"), &text);
    let taken = taken(dir.path());
    let log = Logged::default();
    let (preview, config, results) = tracing::subscriber::with_default(log.clone(), || {
        let items = scan(dir.path(), &taken);
        let ask = [Request {
            key: "claude:mcp:one".to_owned(),
            rename: None,
        }];
        let mut config = Map::new();
        let done = apply(&items, &ask, &taken.skills_root, &mut config);
        let outcome = &done.outcomes[0];
        let result = json!([
            outcome.key,
            outcome.status,
            outcome.reason,
            outcome.needs_key
        ]);
        (items[0].preview(), config, result)
    });
    let saved = config.get("one").cloned().unwrap_or_default();
    let log = log.0.lock().expect("log").clone();
    for place in [
        &preview.to_string(),
        &saved.to_string(),
        &results.to_string(),
        &log,
    ] {
        assert!(!place.contains("SUPER"), "{spec} is in {place}");
    }
    (preview, saved)
}

#[test]
fn an_argument_with_a_key_in_it_is_left_out_whole() {
    for (args, kept) in [
        (
            json!(["--header", "Authorization: Bearer SUPER-1", "/notes"]),
            json!(["/notes"]),
        ),
        (
            json!(["--header=X-Api-Key: SUPER-1", "/notes"]),
            json!(["/notes"]),
        ),
        (
            json!(["-H", "Cookie: session=SUPER-1", "--read-only"]),
            json!(["--read-only"]),
        ),
        (json!(["-HX-Auth-Token: SUPER-1"]), json!([])),
        (
            json!([
                "--headers",
                r#"{"Accept":"text/plain","X-Api-Key":"SUPER-1"}"#
            ]),
            json!([]),
        ),
        (
            json!(["--header", "X-Forwarded: https://me:SUPER-1@example.com"]),
            json!([]),
        ),
        (
            json!(["--env", "API_KEY=SUPER-1", "-e", "MODE=x"]),
            json!(["-e", "MODE=x"]),
        ),
        (
            json!([
                "postgresql://me:SUPER-1@db.example.com/notes",
                "--read-only"
            ]),
            json!(["--read-only"]),
        ),
        (
            json!(["mongodb://me:SUPER-1@a.example.com:27017,b.example.com:27017/notes"]),
            json!([]),
        ),
        (json!(["redis://:SUPER-1@localhost:6379"]), json!([])),
        (
            json!(["postgresql://me:SUPER/1@db.example.com/notes"]),
            json!([]),
        ),
        (
            json!(["--db=postgresql://me:SUPER-1@db.example.com/notes"]),
            json!([]),
        ),
        (
            json!(["https://x.example.com/mcp?region=eu&api_key=SUPER-1"]),
            json!([]),
        ),
        (
            json!(["https://x.example.com/mcp?exampleApiKey=SUPER-1"]),
            json!([]),
        ),
        (
            json!(["https://x.example.com/mcp?access_token=SUPER-1"]),
            json!([]),
        ),
        (
            json!(["https://x.example.com/mcp?signature=SUPER-1"]),
            json!([]),
        ),
        (
            json!(["https://x.example.com/mcp#token=SUPER-1"]),
            json!([]),
        ),
    ] {
        let mut all = vec![json!("-y"), json!("@x/one")];
        all.extend(args.as_array().expect("args").clone());
        let (preview, saved) = import_server(&json!({ "command": "npx", "args": all }));
        assert_eq!(saved["args"], kept, "{args}");
        assert_eq!(preview["needsKey"], json!(true), "{args}");
        assert_eq!(preview["leftOut"], json!(true), "{args}");
    }
}

#[test]
fn a_switch_never_goes_with_a_key() {
    let address = "postgresql://me:SUPER-1@db.example.com/notes";
    for (args, kept, left_out) in [
        // Nothing here is a key.
        (
            json!(["--no-auth", "--read-only"]),
            json!(["--no-auth", "--read-only"]),
            false,
        ),
        (
            json!(["--no-auth=true", "--read-only"]),
            json!(["--no-auth=true", "--read-only"]),
            false,
        ),
        (
            json!(["--auth", "--read-only"]),
            json!(["--auth", "--read-only"]),
            false,
        ),
        (
            json!(["--auth", "-r", "--token"]),
            json!(["--auth", "-r", "--token"]),
            false,
        ),
        (
            json!(["--author", "me", "--authorName=me"]),
            json!(["--author", "me", "--authorName=me"]),
            false,
        ),
        (
            json!(["--keyword", "x", "author=me"]),
            json!(["--keyword", "x", "author=me"]),
            false,
        ),
        // A key, also one that starts like a flag.
        (
            json!(["--token", "SUPER", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--apiKey", "SUPER", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--authorization", "SUPER", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--token", "-SUPER", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--token", "--SUPER+a/b=", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--token", "--SUPERx7Gh2kQ", "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--author=https://me:SUPER-1@x.example.com"]),
            json!([]),
            true,
        ),
        (
            json!([
                "https://me:SUPER-1@author.example.com/?a=b",
                "ghp_SUPERauthor"
            ]),
            json!([]),
            true,
        ),
        (
            json!(["--auth", "--api-key=SUPER", "-r"]),
            json!(["--auth", "-r"]),
            true,
        ),
        (
            json!(["--auth", "--db=redis://:SUPER@localhost"]),
            json!(["--auth"]),
            true,
        ),
        (json!(["--token", "--SUPERabc=", "-r"]), json!(["-r"]), true),
        // An address goes with the flag that takes it, and with no other.
        (
            json!(["--database-url", address, "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--connectionString", address, "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--db", address, "--read-only"]),
            json!(["--read-only"]),
            true,
        ),
        (
            json!(["--read-only", address, "/notes"]),
            json!(["--read-only", "/notes"]),
            true,
        ),
        (
            json!(["--host", "db", address]),
            json!(["--host", "db"]),
            true,
        ),
        (json!(["--no-db", address]), json!(["--no-db"]), true),
        (json!(["--url=here", address]), json!(["--url=here"]), true),
    ] {
        let mut all = vec![json!("@x/one")];
        all.extend(args.as_array().expect("args").clone());
        let (preview, saved) = import_server(&json!({ "command": "npx", "args": all }));
        assert_eq!(saved["args"], kept, "{args}");
        assert_eq!(preview["leftOut"], json!(left_out), "{args}");
        assert_eq!(preview["needsKey"], json!(left_out), "{args}");
    }
}

#[test]
fn harmless_headers_and_addresses_stay() {
    for args in [
        json!([
            "--header",
            "X-Region: eu",
            "--header=Accept: text/plain, text/html"
        ]),
        json!(["-H", "Accept: text/plain", "-e", "MODE=x", "--read-only"]),
        json!(["https://x.example.com:8443/@scope/one?region=eu&page=2#top"]),
        json!([
            "http://[::1]/@scope/one",
            "postgresql://me@localhost:5432/notes"
        ]),
        json!([
            "me@example.com",
            "/home/me/Projects/2026-Notes/chapters",
            "C:\\Users\\me@work"
        ]),
    ] {
        let mut all = vec![json!("@x/one")];
        all.extend(args.as_array().expect("args").clone());
        let (preview, saved) = import_server(&json!({ "command": "npx", "args": all }));
        assert_eq!(saved["args"], args);
        assert_eq!(preview["needsKey"], json!(false), "{args}");
        assert_eq!(preview["leftOut"], json!(false), "{args}");
    }
}

#[test]
fn a_remote_server_is_saved_without_the_key_in_its_address() {
    for (url, kept) in [
        (
            "https://me:SUPER-1@x.example.com/mcp",
            "https://x.example.com/mcp",
        ),
        (
            "https://x.example.com/mcp?api_key=SUPER-1",
            "https://x.example.com/mcp",
        ),
        (
            "https://x.example.com/mcp?region=eu&token=SUPER-1&page=2",
            "https://x.example.com/mcp?region=eu&page=2",
        ),
    ] {
        let (preview, saved) = import_server(&json!({ "url": url }));
        assert_eq!(saved["url"], json!(kept));
        assert_eq!(preview["needsKey"], json!(true), "{url}");
        assert_eq!(preview["leftOut"], json!(true), "{url}");
    }
    // An address without a key is saved letter by letter.
    let plain = "https://x.example.com?b=1&a=%7e";
    let (preview, saved) = import_server(&json!({ "url": plain }));
    assert_eq!(saved["url"], json!(plain));
    assert_eq!(preview["leftOut"], json!(false));

    // Without its path this one would be another address, so it is not imported.
    let url = "https://x.example.com/ghp_SUPER1234567890abcdefgh/mcp";
    let (preview, saved) = import_server(&json!({ "url": url }));
    assert_eq!(preview["supported"], json!(false));
    assert_eq!(preview["note"], json!("keyInAddress"));
    assert_eq!(saved, Value::Null);
}

#[test]
fn a_row_says_when_there_is_no_field_for_the_key() {
    let env = json!({ "DATABASE": "postgresql://me:SUPER-1@db.example.com/notes", "MODE": "x" });
    let (preview, saved) =
        import_server(&json!({ "command": "npx", "args": ["@x/one"], "env": env }));
    assert_eq!(saved["env"], json!({ "MODE": "x" }));
    assert_eq!(saved["envDeclarations"][0]["key"], json!("DATABASE"));
    assert_eq!(preview["needsKey"], json!(true));
    assert_eq!(preview["leftOut"], json!(false), "it has a field");

    let headers = json!({ "Authorization": "Bearer SUPER-1" });
    let (preview, _) =
        import_server(&json!({ "url": "https://x.example.com/mcp", "headers": headers }));
    assert_eq!(preview["leftOut"], json!(true));

    let (preview, _) = import_server(&json!({ "command": "one --token SUPER-1" }));
    assert_eq!(preview["description"], json!("one"));
}
