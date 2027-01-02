//! Pure rules behind the MCP channels: the enabled list, the save checks, the credential split and the
//! catalogue's custom entries. Ports of the checks in main.cjs and secrets.cjs `adopt`.

pub use draggy_js::truthy;
use serde_json::{Map, Value, json};

/// The workspace key the enabled list is kept under. Chat and every project share it.
pub const DEFAULT_WORKSPACE: &str = "default";

/// The npm registry page a custom package links to when it names no docs.
const NPM_PAGE: &str = "https://www.npmjs.com/package/";

/// The value as `String(value)` reads it. Absent and null read as empty.
pub fn text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// The first truthy candidate as text, else the fallback. Mirrors `a || b || fallback`.
fn pick(candidates: &[Option<&Value>], fallback: &str) -> String {
    candidates
        .iter()
        .find(|candidate| truthy(**candidate))
        .map(|candidate| text(*candidate))
        .unwrap_or_else(|| fallback.to_owned())
}

/// The ids switched on. The default workspace's list wins; without one, the per-server flags count.
pub fn enabled_ids(record: &Value, config: &Map<String, Value>) -> Vec<String> {
    if let Some(ids) = record.get(DEFAULT_WORKSPACE).and_then(Value::as_array) {
        return ids.iter().map(|id| text(Some(id))).collect();
    }
    config
        .iter()
        .filter(|(_, entry)| truthy(entry.get("enabled")))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The list with `id` added or removed. An id already in the list keeps its place.
pub fn with_enabled(mut ids: Vec<String>, id: &str, enabled: bool) -> Vec<String> {
    if !enabled {
        ids.retain(|known| known != id);
    } else if !ids.iter().any(|known| known == id) {
        ids.push(id.to_owned());
    }
    ids
}

/// Whether an address is https, or plain http to this computer. The host is compared whole, as the request reads it.
pub fn is_safe_remote(url: &str) -> bool {
    let Ok(url) = tauri::Url::parse(url) else {
        return false;
    };
    match url.scheme() {
        "https" => true,
        "http" => matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")),
        _ => false,
    }
}

/// An npm package name: an optional `@scope/` then a name, letters, digits and `-._~`.
pub fn valid_package(name: &str) -> bool {
    let (scope, bare) = match name.strip_prefix('@') {
        Some(rest) => match rest.split_once('/') {
            Some((scope, bare)) => (Some(scope), bare),
            None => return false,
        },
        None => (None, name),
    };
    let segment = |part: &str| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphanumeric() || "-~".contains(first))
            && chars.all(|c| c.is_ascii_alphanumeric() || "-._~".contains(c))
    };
    scope.is_none_or(segment) && segment(bare)
}

/// What `mcp:save` writes: the server's config entry, and the secret fields to move into the keystore.
pub struct Save {
    pub entry: Value,
    /// Present when the entry had secret fields, even empty ones. Empty values are not stored.
    pub secrets: Option<Map<String, Value>>,
}

/// What an import or the registry says about a package server: how it is started, and which fields it asks for.
const DECLARED: [&str; 3] = ["args", "argumentsList", "envDeclarations"];

/// Whether the server itself calls this field a secret, whatever its name looks like.
fn declares_secret(entry: &Value, field: &str) -> bool {
    let declared = entry.get("envDeclarations").and_then(Value::as_array);
    declared.into_iter().flatten().any(|one| {
        one.get("key").and_then(Value::as_str) == Some(field) && truthy(one.get("secret"))
    })
}

/// Gives a server back what an older version dropped when it was saved, from the same server found by an import.
/// False when it lost nothing. A list that was emptied is still there, so it stays empty.
pub fn restore(stored: &mut Value, found: &Value) -> bool {
    let is_same = |field| stored.get(field).is_some() && stored.get(field) == found.get(field);
    if !is_same("package") || !is_same("name") {
        return false;
    }
    let Some(stored) = stored.as_object_mut() else {
        return false;
    };
    let mut has_lost = false;
    for field in DECLARED {
        let items = found.get(field).and_then(Value::as_array);
        if let Some(items) = items.filter(|items| !items.is_empty())
            && !stored.contains_key(field)
        {
            stored.insert(field.to_owned(), json!(items));
            has_lost = true;
        }
    }
    has_lost
}

/// Checks a save and builds the entry. `existing` is the stored entry; `known` says the catalogue lists the id.
pub fn plan_save(
    id: &str,
    entry: &Value,
    existing: Option<&Value>,
    known: bool,
    is_secret: impl Fn(&str) -> bool,
) -> Result<Save, String> {
    let url = match entry.get("url") {
        Some(Value::String(url)) => url.trim().to_owned(),
        _ => String::new(),
    };
    let package = match (
        entry.get("package"),
        existing.and_then(|old| old.get("package")),
    ) {
        (Some(Value::String(pkg)), _) => pkg.trim().to_owned(),
        (_, Some(Value::String(pkg))) => pkg.trim().to_owned(),
        _ => String::new(),
    };
    let command = match (
        entry.get("command"),
        existing.and_then(|old| old.get("command")),
    ) {
        (Some(Value::String(cmd)), _) | (_, Some(Value::String(cmd))) => cmd.trim().to_owned(),
        _ => String::new(),
    };
    // A new server under an id in use would replace that server, and deleting it would erase that server's key.
    // Two that only differ in their arguments look alike, so the page says when it adds one.
    let own = |value: Option<&Value>, field: &str| {
        value
            .and_then(|value| value.get(field))
            .and_then(Value::as_str)
            .map_or("", str::trim)
            .to_owned()
    };
    let taken = known || existing.is_some();
    if taken
        && (truthy(entry.get("isNew"))
            || ["url", "package", "command"].into_iter().any(|field| {
                let new = own(Some(entry), field);
                !new.is_empty() && new != own(existing, field)
            }))
    {
        return Err(format!(
            "A server called \"{id}\" already exists. Choose another name."
        ));
    }
    if !known && url.is_empty() && package.is_empty() && command.is_empty() {
        return Err(format!("There is no server called \"{id}\"."));
    }
    if !url.is_empty() && !is_safe_remote(&url) {
        return Err("A remote server has to be an https address, or a local one.".to_owned());
    }
    if !package.is_empty() && !valid_package(&package) {
        return Err("That is not a valid npm package name.".to_owned());
    }

    // A malformed env would start the server with none of its variables, so it is refused instead.
    let env_in = match entry.get("env") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(env)) => env.clone(),
        Some(_) => {
            return Err("A server's environment has to be a set of names and values.".to_owned());
        }
    };
    let is_secret = |field: &str| {
        is_secret(field)
            || declares_secret(entry, field)
            || existing.is_some_and(|old| declares_secret(old, field))
    };
    let secret_fields: Map<String, Value> = env_in
        .iter()
        // A local server's variables are often keys, and nothing says which, so all go to the keystore.
        .filter(|(field, _)| !command.is_empty() || is_secret(field))
        .map(|(field, value)| (field.clone(), value.clone()))
        .collect();
    let secrets = (!secret_fields.is_empty()).then(|| secret_fields.clone());
    let env: Map<String, Value> = env_in
        .into_iter()
        .filter(|(field, _)| !secret_fields.contains_key(field))
        .collect();

    let old = |field: &str| existing.and_then(|old| old.get(field));
    let mut out = Map::new();
    out.insert("enabled".into(), json!(truthy(entry.get("enabled"))));
    out.insert("env".into(), Value::Object(env));
    out.insert(
        "arguments".into(),
        match entry.get("arguments") {
            Some(Value::Object(args)) => Value::Object(args.clone()),
            _ => json!({}),
        },
    );
    if !url.is_empty() {
        out.insert("url".into(), json!(url));
        out.insert("name".into(), json!(pick(&[entry.get("name")], id)));
    }
    if !known && package.is_empty() && !command.is_empty() {
        let args: Vec<String> = match entry.get("args").or_else(|| old("args")) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        out.insert("command".into(), json!(command));
        out.insert("args".into(), json!(args));
        let cwd = pick(&[entry.get("cwd"), old("cwd")], "");
        if !cwd.trim().is_empty() {
            out.insert("cwd".into(), json!(cwd.trim()));
        }
        out.insert(
            "name".into(),
            json!(pick(&[entry.get("name"), old("name")], id)),
        );
    }
    if !known && !package.is_empty() {
        out.insert("package".into(), json!(package));
        out.insert(
            "name".into(),
            json!(pick(&[entry.get("name"), old("name")], id)),
        );
        out.insert(
            "description".into(),
            json!(pick(&[entry.get("description"), old("description")], "")),
        );
        out.insert(
            "docs".into(),
            json!(pick(&[entry.get("docs"), old("docs")], "")),
        );
        out.insert("source".into(), json!("registry"));
        for field in DECLARED {
            if let Some(Value::Array(items)) = entry.get(field).or_else(|| old(field)) {
                out.insert(field.to_owned(), json!(items));
            }
        }
    }
    Ok(Save {
        entry: Value::Object(out),
        secrets,
    })
}

/// The entries the user added from the registry: they have a package and no shipped catalogue id.
pub fn custom_entries(config: &Map<String, Value>, shipped: &[String]) -> Vec<Value> {
    config
        .iter()
        .filter_map(|(id, entry)| {
            if shipped.contains(id) {
                return None;
            }
            if let Some(command) = entry
                .get("command")
                .and_then(Value::as_str)
                .filter(|cmd| !cmd.is_empty())
                && entry.get("package").is_none()
            {
                return Some(json!({
                    "id": id,
                    "name": pick(&[entry.get("name")], id),
                    "description": command,
                    "command": command,
                    "args": entry.get("args").cloned().unwrap_or_else(|| json!([])),
                    "source": "local",
                }));
            }
            let package = entry.get("package").and_then(Value::as_str)?;
            if package.is_empty() || shipped.contains(id) {
                return None;
            }
            let list = |field: &str| match entry.get(field) {
                Some(Value::Array(items)) => Value::Array(items.clone()),
                _ => json!([]),
            };
            Some(json!({
                "id": id,
                "name": pick(&[entry.get("name")], id),
                "description": pick(&[entry.get("description")], ""),
                "package": package,
                "docs": pick(&[entry.get("docs")], &format!("{NPM_PAGE}{package}")),
                "args": list("args"),
                "arguments": list("argumentsList"),
                "env": list("envDeclarations"),
                "source": "registry",
            }))
        })
        .collect()
}

/// Marks an entry whose saved secrets could not be read, so that a save of it adds to them and drops none.
pub const KEYS_UNREAD: &str = "keysUnread";

/// Marks an entry whose sign-in would be lost on quitting.
pub const SIGN_IN_UNSAVED: &str = "signInUnsaved";

/// Puts a mark on what the page is shown of an entry. A damaged entry, which is no object, is left as it is.
pub fn mark(shown: &mut Value, name: &str) {
    if let Some(entry) = shown.as_object_mut() {
        entry.insert(name.to_owned(), json!(true));
    }
}

/// The filled secret fields of a save, laid over those that stay stored.
pub fn fields_to_store(
    mut stay: Map<String, Value>,
    given: &Map<String, Value>,
) -> Map<String, Value> {
    for (field, value) in given {
        if !text(Some(value)).is_empty() {
            stay.insert(field.clone(), value.clone());
        }
    }
    stay
}

/// The entry with its env merged over the secrets kept for its server. The stored secrets win. `rename` puts values saved
/// by an earlier version under the names the server reads now; saving the server stores them that way.
pub fn with_secrets(
    entry: &Value,
    owner: &Map<String, Value>,
    rename: impl Fn(&Map<String, Value>) -> Option<Map<String, Value>>,
) -> Value {
    let mut out = entry.clone();
    if let Some(object) = out.as_object_mut() {
        let mut env = entry
            .get("env")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        env.extend(owner.clone());
        let env = rename(&env).unwrap_or(env);
        object.insert("env".into(), Value::Object(env));
    }
    out
}

/// The trimmed config and each server's moved secret fields.
pub type Adopted = (Map<String, Value>, Vec<(String, Map<String, Value>)>);

/// Moves secret env fields out of the config. Returns the trimmed config and each server's moved fields.
pub fn adopt(config: &Map<String, Value>, is_secret: impl Fn(&str, &str) -> bool) -> Adopted {
    let mut records = Map::new();
    let mut moved = Vec::new();
    for (id, declaring) in config {
        let mut entry = declaring.clone();
        let mut taken = Map::new();
        if let Some(env) = entry.get_mut("env").and_then(Value::as_object_mut) {
            let fields: Vec<String> = env
                .iter()
                .filter(|(field, value)| {
                    (is_secret(id, field) || declares_secret(declaring, field))
                        && !text(Some(value)).is_empty()
                })
                .map(|(field, _)| field.clone())
                .collect();
            for field in fields {
                if let Some(value) = env.remove(&field) {
                    taken.insert(field, value);
                }
            }
        }
        if !taken.is_empty() {
            moved.push((id.clone(), taken));
        }
        records.insert(id.clone(), entry);
    }
    (records, moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabled_falls_back_to_the_per_server_flags() {
        let config = json!({"a": {"enabled": true}, "b": {"enabled": false}});
        let config = config.as_object().unwrap();
        assert_eq!(enabled_ids(&json!({}), config), vec!["a".to_owned()]);
        let record = json!({"default": ["b"]});
        assert_eq!(enabled_ids(&record, config), vec!["b".to_owned()]);
    }

    #[test]
    fn enabling_keeps_the_order_and_disabling_removes() {
        let ids = with_enabled(vec!["a".into()], "b", true);
        let ids = with_enabled(ids, "a", true);
        assert_eq!(ids, vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(with_enabled(ids, "a", false), vec!["b".to_owned()]);
    }

    #[test]
    fn remote_addresses_must_be_https_or_local() {
        assert!(is_safe_remote("https://example.com/mcp"));
        assert!(is_safe_remote("HTTP://127.0.0.1:8080"));
        assert!(is_safe_remote("http://localhost:3000/mcp"));
        assert!(is_safe_remote("http://LOCALHOST"));
        for refused in [
            "http://example.com",
            "http://localhost.example.com/mcp",
            "http://localhost@example.com/mcp",
            "http://localhost:3000@example.com/mcp",
            "http://127.0.0.1.example.com/mcp",
            "http://127.0.0.10/mcp",
            "https://",
            "localhost:3000",
            "",
        ] {
            assert!(!is_safe_remote(refused), "{refused}");
        }
        assert!(is_safe_remote("http://[::1]:3000/mcp"));
    }

    #[test]
    fn package_names_follow_the_npm_shape() {
        assert!(valid_package("left-pad"));
        assert!(valid_package("@scope/tool.name"));
        assert!(!valid_package("@scope"));
        assert!(!valid_package("bad name"));
        assert!(!valid_package("-/x"));
    }

    #[test]
    fn a_save_moves_secrets_out_of_the_entry() {
        let entry = json!({"enabled": true, "env": {"TOKEN": "t", "MODE": "x"}});
        let plan = plan_save("github", &entry, None, true, |f| f == "TOKEN").unwrap();
        assert_eq!(plan.entry["env"], json!({"MODE": "x"}));
        assert_eq!(plan.secrets.unwrap()["TOKEN"], json!("t"));
    }

    #[test]
    fn values_saved_by_an_earlier_version_are_read_under_their_new_names() {
        let read = |id: &str, entry: Value, kept: Value| {
            with_secrets(&entry, kept.as_object().unwrap(), |env| {
                draggy_mcp::catalogue::renamed_fields(id, env)
            })["env"]
                .clone()
        };
        assert_eq!(
            read("discord", json!({"env": {}}), json!({"DISCORD_TOKEN": "t"})),
            json!({"DISCORD_BOT_TOKEN": "t"})
        );
        assert_eq!(
            read(
                "meilisearch",
                json!({"env": {"MEILISEARCH_HOST": "http://localhost:7700"}}),
                json!({"MEILISEARCH_API_KEY": "k"})
            ),
            json!({"MEILISEARCH_API_KEY": "k", "MEILISEARCH_URL": "http://localhost:7700"})
        );
        // A name another server happens to use is left alone.
        assert_eq!(
            read(
                "local-bot",
                json!({"env": {}}),
                json!({"DISCORD_TOKEN": "t"})
            ),
            json!({"DISCORD_TOKEN": "t"})
        );
    }

    #[test]
    fn a_save_drops_no_secret_the_form_could_not_show() {
        let fields = |value: Value| value.as_object().cloned().unwrap_or_default();
        let saved = fields(json!({"TOKEN": "old", "OTHER": "old"}));
        let given = fields(json!({"OTHER": "new", "TOKEN": ""}));

        let kept = fields_to_store(saved, &given);
        assert_eq!(Value::Object(kept), json!({"TOKEN": "old", "OTHER": "new"}));
        // A form that showed the saved token and now has none was emptied on purpose.
        let emptied = fields_to_store(Map::new(), &given);
        assert_eq!(Value::Object(emptied), json!({"OTHER": "new"}));

        let marked = json!({ KEYS_UNREAD: true });
        let plan = plan_save("github", &marked, None, true, |_| true).unwrap();
        assert_eq!(plan.entry.get(KEYS_UNREAD), None);
    }

    #[test]
    fn a_damaged_entry_is_shown_without_a_mark() {
        let mut entry = json!({"enabled": true});
        mark(&mut entry, KEYS_UNREAD);
        assert_eq!(entry, json!({"enabled": true, "keysUnread": true}));

        for damaged in [json!(null), json!("text"), json!([1]), json!(7)] {
            let mut shown = with_secrets(&damaged, &Map::new(), |_| None);
            mark(&mut shown, KEYS_UNREAD);
            assert_eq!(shown, damaged);
        }
    }

    #[test]
    fn a_malformed_env_is_refused_rather_than_dropped() {
        let entry = json!({"enabled": true, "env": ["TOKEN=t"]});
        assert!(plan_save("github", &entry, None, true, |_| false).is_err());
    }

    #[test]
    fn a_local_command_is_kept_with_its_env_in_the_keystore() {
        let entry = json!({"command": " /opt/tool ", "args": ["--stdio"], "cwd": "/work", "env": {"TOKEN": "t"}, "name": "Tool"});
        let plan = plan_save("tool", &entry, None, false, |_| false)
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(plan.entry["command"], json!("/opt/tool"));
        assert_eq!(plan.entry["args"], json!(["--stdio"]));
        assert_eq!(plan.entry["cwd"], json!("/work"));
        assert_eq!(plan.entry["env"], json!({}));
        assert_eq!(plan.secrets.map(Value::Object), Some(json!({"TOKEN": "t"})));
        let listed = custom_entries(&Map::from_iter([("tool".to_owned(), plan.entry)]), &[]);
        assert_eq!(listed[0]["source"], json!("local"));
    }

    #[test]
    fn an_unknown_id_without_package_or_url_is_refused() {
        let error = plan_save("nope", &json!({}), None, false, |_| false).err();
        assert_eq!(
            error.as_deref(),
            Some("There is no server called \"nope\".")
        );
    }

    #[test]
    fn a_new_server_cannot_take_an_id_in_use() {
        let remote = json!({"url": "https://mcp.example.com/mcp"});
        let catalogue = json!({"enabled": true, "env": {}});
        assert!(plan_save("notion", &remote, Some(&catalogue), true, |_| false).is_err());
        assert!(plan_save("notion", &remote, None, true, |_| false).is_err());
        let other = json!({"url": "https://other.example.com/mcp"});
        assert!(plan_save("mine", &remote, Some(&other), false, |_| false).is_err());
        let local = json!({"command": "uvx", "args": ["a"]});
        let npx = json!({"command": "npx"});
        assert!(plan_save("local-a", &npx, Some(&local), false, |_| false).is_err());
        let package = json!({"package": "pkg-b"});
        let stored = json!({"package": "pkg-a"});
        assert!(plan_save("mine", &package, Some(&stored), false, |_| false).is_err());
    }

    #[test]
    fn a_new_server_cannot_replace_one_that_runs_the_same_program() {
        let stored = json!({"command": "npx", "args": ["files"], "name": "\u{30d5}"});
        let new = json!({"command": "npx", "args": ["notes"], "name": "\u{30ce}", "isNew": true});
        let save = |existing| plan_save("local-server", &new, existing, false, |_| false);
        assert!(save(Some(&stored)).is_err());
        let saved = save(None).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(saved.entry.get("isNew"), None);
    }

    #[test]
    fn an_edit_keeps_its_id() {
        let stored = json!({"url": "https://mcp.example.com/mcp", "enabled": false});
        let edit = json!({"url": "https://mcp.example.com/mcp", "enabled": true});
        assert!(plan_save("mine", &edit, Some(&stored), false, |_| false).is_ok());
        let local = json!({"command": "uvx", "args": ["a"]});
        let edit = json!({"command": "uvx", "args": ["b"], "env": {"K": "v"}});
        assert!(plan_save("local-a", &edit, Some(&local), false, |_| false).is_ok());
        let edit = json!({"enabled": true});
        let stored = json!({"enabled": false});
        assert!(plan_save("github", &edit, Some(&stored), true, |_| false).is_ok());
    }

    fn imported() -> Value {
        json!({
            "enabled": false, "name": "Files", "package": "@x/files", "source": "registry",
            "args": ["/home/me/notes", "--read-only"], "env": {"MODE": "x"}, "arguments": {},
            "argumentsList": [{"key": "folder", "label": "Folder"}],
            "envDeclarations": [{"key": "AUTH", "label": "AUTH", "required": true, "secret": true}],
        })
    }

    fn saved(entry: &Value, existing: Option<&Value>) -> Save {
        plan_save("files", entry, existing, false, |_| false)
            .unwrap_or_else(|error| panic!("{error}"))
    }

    #[test]
    fn a_package_server_keeps_its_arguments_and_fields_when_it_is_saved() {
        let stored = imported();
        let mut whole = stored.clone();
        whole["enabled"] = json!(true);
        for sent in [whole, json!({"enabled": true, "package": "@x/files"})] {
            let kept = saved(&sent, Some(&stored)).entry;
            for field in ["args", "argumentsList", "envDeclarations"] {
                assert_eq!(kept[field], stored[field], "{field} of {sent}");
            }
        }
        // A new one has them from what the page sends.
        assert_eq!(saved(&stored, None).entry["args"], stored["args"]);
    }

    #[test]
    fn arguments_that_were_emptied_stay_empty() {
        let emptied = json!({"enabled": true, "args": [], "envDeclarations": []});
        let kept = saved(&emptied, Some(&imported())).entry;
        assert_eq!(kept["args"], json!([]));
        assert_eq!(kept["envDeclarations"], json!([]));
        // It counts as emptied from then on, so an import does not fill it again.
        let mut kept = kept;
        assert!(!restore(&mut kept, &imported()));
    }

    #[test]
    fn a_field_the_server_calls_secret_never_stays_in_the_list() {
        let mut entry = imported();
        entry["env"] = json!({"AUTH": "a", "MODE": "x"});
        let plan = saved(&entry, None);
        assert_eq!(plan.entry["env"], json!({"MODE": "x"}));
        assert_eq!(plan.secrets.map(Value::Object), Some(json!({"AUTH": "a"})));

        // The stored server says it when the page does not.
        let sent = json!({"env": {"AUTH": "b"}});
        assert_eq!(saved(&sent, Some(&imported())).entry["env"], json!({}));

        let config = Map::from_iter([("files".to_owned(), entry)]);
        let (records, moved) = adopt(&config, |_, _| false);
        assert_eq!(records["files"]["env"], json!({"MODE": "x"}));
        assert_eq!(moved[0].1["AUTH"], json!("a"));
    }

    #[test]
    fn the_key_of_a_server_with_an_address_goes_to_the_keystore_too() {
        let entry =
            json!({"url": "https://mcp.example.com/mcp", "env": {"API_KEY": "k", "MODE": "x"}});
        let plan = plan_save("mine", &entry, None, false, |field| field == "API_KEY")
            .unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(plan.entry["env"], json!({"MODE": "x"}));
        assert_eq!(
            plan.secrets.map(Value::Object),
            Some(json!({"API_KEY": "k"}))
        );
    }

    #[test]
    fn an_import_gives_a_server_back_only_what_it_lost() {
        let found = imported();
        let mut lost = found.clone();
        for field in ["args", "argumentsList", "envDeclarations"] {
            lost.as_object_mut().unwrap().remove(field);
        }
        lost["enabled"] = json!(true);
        lost["env"] = json!({"MODE": "mine"});

        let mut stored = lost.clone();
        assert!(restore(&mut stored, &found));
        assert_eq!(stored["args"], found["args"]);
        assert_eq!(stored["envDeclarations"], found["envDeclarations"]);
        assert_eq!(stored["enabled"], json!(true));
        assert_eq!(stored["env"], json!({"MODE": "mine"}));
        assert!(!restore(&mut stored, &found), "nothing is missing now");

        for (field, other) in [("package", "@y/files"), ("name", "Other")] {
            let mut stored = lost.clone();
            stored[field] = json!(other);
            let before = stored.clone();
            assert!(!restore(&mut stored, &found), "{field}");
            assert_eq!(stored, before);
        }
    }

    #[test]
    fn adopt_moves_only_secret_text() {
        let config = json!({"s": {"env": {"KEY": "k", "EMPTY": "", "PLAIN": "p"}}});
        let (records, moved) = adopt(config.as_object().unwrap(), |_, f| f != "PLAIN");
        assert_eq!(records["s"]["env"], json!({"EMPTY": "", "PLAIN": "p"}));
        assert_eq!(moved[0].1["KEY"], json!("k"));
    }

    #[test]
    fn custom_entries_skip_shipped_ids() {
        let config = json!({"mine": {"package": "pkg-a"}, "shipped": {"package": "x"}});
        let out = custom_entries(config.as_object().unwrap(), &["shipped".to_owned()]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["docs"], json!("https://www.npmjs.com/package/pkg-a"));
    }
}
