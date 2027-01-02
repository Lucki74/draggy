//! Handlers for the skill channels. The listing and reads come from draggy_tools::skills; this file finds the roots
//! and keeps the user's switches in the key-value store.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use draggy_storage::Storage;
use draggy_tools::files::write_whole;
use draggy_tools::skills::{
    EVERY_SKILL, MAX_SKILL_BYTES, ReadOptions, Roots, Skill, SkillError, SkillRead, SkillText,
    Skills, description_line, open_own, save_own,
};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use super::aside::SKILLS as SWITCHES;
use super::storage::{blocking, js_string, refused, truthy, workspace_root};
use super::{IpcError, Registry};
use crate::AppState;

const UNREAD: &str =
    "Draggy could not read which skills are on, so they stay off for now. Try again.";
const NOT_SAVED: &str = "Draggy could not save the skill switch.";
const LIBRARY_DIR: &str = "skills-library";

/// One process-wide layer: it remembers the last listing so installs and switches are logged once.
static SKILLS: LazyLock<Skills> = LazyLock::new(Skills::default);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "skills:list" => list);
    register!(registry, "skills:read" => read);
    register!(registry, "skills:set-enabled" => set_enabled);
    register!(registry, "skills:open" => open);
    register!(registry, "skills:for-editing" => for_editing);
    register!(registry, "skills:save" => save);
    register!(registry, "skills:diagnose" => diagnose);
}

/// Diagnoses installed skills via `draggy_agent::skill_doctor`.
async fn diagnose(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let skills: Vec<draggy_agent::skill_doctor::DoctorSkill> = args
        .first()
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| IpcError::Failed(format!("invalid skills payload: {error}")))?
        .unwrap_or_default();
    let bodies: BTreeMap<String, String> = args
        .get(1)
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| IpcError::Failed(format!("invalid skill bodies payload: {error}")))?
        .unwrap_or_default();
    let usage: draggy_agent::skill_doctor::SkillUsageMap = args
        .get(2)
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| IpcError::Failed(format!("invalid skill usage payload: {error}")))?
        .unwrap_or_default();
    let summary = draggy_agent::skill_doctor::diagnose_skills(&skills, &bodies, &usage);
    Ok(json!({ "success": true, "summary": summary }))
}

/// The shipped skills: the resource folder in a packaged build, the source folder in a debug one.
fn library_root(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = app
        .path()
        .resource_dir()
        .map(|dir| dir.join(LIBRARY_DIR))
        .into_iter()
        .collect();
    if cfg!(debug_assertions) {
        candidates.push(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join(LIBRARY_DIR),
        );
    }
    candidates.into_iter().find(|dir| dir.is_dir())
}

fn roots(app: &AppHandle, project: Option<PathBuf>) -> Roots {
    let data_dir = app.state::<AppState>().storage.data_dir().to_path_buf();
    Roots {
        library: library_root(app),
        user: Some(data_dir.join("skills")),
        project,
    }
}

/// The skill folders and the user's switches, for the agent's skill tools.
pub(crate) fn agent_roots(
    app: &AppHandle,
    project: Option<PathBuf>,
) -> (Roots, BTreeMap<String, bool>) {
    let storage = app.state::<AppState>().storage.handle();
    (
        roots(app, project),
        stored_switches(storage.as_deref()).unwrap_or_else(|_| all_off()),
    )
}

/// The switches while they cannot be read: every skill is off, so none is on that the user switched off.
fn all_off() -> BTreeMap<String, bool> {
    BTreeMap::from([(EVERY_SKILL.to_owned(), false)])
}

fn bool_overrides(map: &Map<String, Value>) -> BTreeMap<String, bool> {
    map.iter()
        .filter_map(|(id, value)| value.as_bool().map(|flag| (id.clone(), flag)))
        .collect()
}

/// The switches the user has flipped, by skill id. A skill without one keeps its default.
fn stored_overrides(storage: Option<&Storage>) -> Result<Map<String, Value>, &'static str> {
    let raw = SWITCHES.read(storage.ok_or(UNREAD)?).map_err(|_| UNREAD)?;
    let saved = raw.and_then(|raw| serde_json::from_str(&raw).ok());
    Ok(saved.unwrap_or_default())
}

fn stored_switches(storage: Option<&Storage>) -> Result<BTreeMap<String, bool>, &'static str> {
    stored_overrides(storage).map(|map| bool_overrides(&map))
}

/// Flips one switch and keeps the others. Nothing is saved over switches that could not be read.
fn save_switch(storage: Option<&Storage>, id: String, enabled: bool) -> Result<(), &'static str> {
    // Two switches flipped at once must both stay.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let changed = with_switch(stored_overrides(storage)?, id, enabled);
    storage
        .ok_or(NOT_SAVED)?
        .set_value(SWITCHES.key, &changed)
        .map_err(|_| NOT_SAVED)
}

/// `problem` says why the switches shown are not the saved ones.
fn listing_reply(skills: &[Skill], problem: Option<&str>) -> Value {
    let mut reply = json!({ "success": true, "skills": skills });
    if let Some(problem) = problem {
        reply["problem"] = json!(problem);
    }
    reply
}

/// The reply for a read. A file read carries the file and an empty body.
fn read_reply(result: Result<SkillRead, SkillError>) -> Value {
    match result {
        Ok(read) => {
            let mut reply = json!({ "success": true, "skill": read.skill });
            if let Some(file) = read.file {
                reply["file"] = json!(file);
            }
            reply
        }
        Err(error) => json!({ "success": false, "error": error.to_string() }),
    }
}

/// The overrides with one switch set, as the JSON the store keeps.
fn with_switch(mut overrides: Map<String, Value>, id: String, enabled: bool) -> String {
    overrides.insert(id, Value::Bool(enabled));
    Value::Object(overrides).to_string()
}

async fn list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = js_string(args.first());
    let project = workspace_root(&app, &workspace).await;
    let roots = roots(&app, project);
    let storage = app.state::<AppState>().storage.handle();
    blocking(move || {
        let (switches, problem) = match stored_switches(storage.as_deref()) {
            Ok(switches) => (switches, None),
            Err(problem) => (all_off(), Some(problem)),
        };
        listing_reply(&SKILLS.list(&roots, &switches), problem)
    })
    .await
}

async fn read(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = js_string(args.first());
    let id = js_string(args.get(1));
    let options = args.get(2);
    let enabled_only = options
        .and_then(|value| value.get("enabledOnly"))
        .is_some_and(truthy);
    let file = options
        .and_then(|value| value.get("file"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let project = workspace_root(&app, &workspace).await;
    let roots = roots(&app, project);
    let storage = app.state::<AppState>().storage.handle();
    blocking(move || {
        let options = ReadOptions {
            overrides: stored_switches(storage.as_deref()).unwrap_or_else(|_| all_off()),
            enabled_only,
            file,
        };
        read_reply(SKILLS.read(&roots, &id, &options))
    })
    .await
}

async fn set_enabled(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = js_string(args.first());
    let enabled = args.get(1).is_some_and(truthy);
    let storage = app.state::<AppState>().storage.handle();
    blocking(move || match save_switch(storage.as_deref(), id, enabled) {
        Ok(()) => json!({ "success": true }),
        Err(problem) => refused(problem),
    })
    .await
}

/// A folder name a skill may take: lowercase letters, digits and hyphens, starting with a letter or digit.
fn valid_slug(slug: &str) -> bool {
    let bytes = slug.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Writes a new `<root>/<slug>/SKILL.md`. The slug is the folder name and the skill's id, so nothing else can steer the path.
/// Returns the error text the renderer shows, or the folder written.
fn write_user_skill(
    root: &Path,
    slug: &str,
    description: &str,
    body: &str,
) -> Result<PathBuf, String> {
    if !valid_slug(slug) {
        return Err(
            "The name must be lowercase letters, digits and hyphens, up to 64 characters."
                .to_owned(),
        );
    }
    let description = description.split_whitespace().collect::<Vec<_>>().join(" ");
    if description.is_empty() {
        return Err("The description is empty.".to_owned());
    }
    let text = format!(
        "---\nname: {slug}\n{}\n---\n\n{}\n",
        description_line(&description, "\n"),
        body.trim()
    );
    if text.len() > MAX_SKILL_BYTES {
        return Err(SkillError::TooLarge.to_string());
    }
    // The file must read back as the skill that was meant, or the description holds something the format cannot carry.
    match draggy_tools::skills::parse_skill(&text) {
        Some(read) if read.name == slug && !read.description.is_empty() => {}
        _ => return Err("The description cannot be written in a skill file.".to_owned()),
    }

    let folder = root.join(slug);
    let file = folder.join("SKILL.md");
    if file.exists() {
        return Err(format!("A skill called {slug} already exists."));
    }
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    write_whole(&file, text.as_bytes()).map_err(|error| error.to_string())?;
    Ok(folder)
}

/// The reply that opens one of the user's own skills in the editor.
fn editing_reply(result: Result<SkillText, SkillError>) -> Value {
    match result {
        Ok(skill) => json!({ "success": true, "skill": skill }),
        Err(error) => json!({ "success": false, "error": error.to_string() }),
    }
}

async fn for_editing(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = js_string(args.first());
    let root = app.state::<AppState>().storage.data_dir().join("skills");
    blocking(move || editing_reply(open_own(&root, &id))).await
}

/// Writes a new skill, or saves one that was opened for editing when the request carries the text it had then.
async fn save(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request = args.first().cloned().unwrap_or(Value::Null);
    let text = |key: &str| {
        request
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let (name, description, body) = (text("name"), text("description"), text("body"));
    let opened = request
        .get("opened")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let root = app.state::<AppState>().storage.data_dir().join("skills");
    blocking(move || {
        let saved = match opened {
            Some(opened) => save_own(&root, &name, &description, &body, &opened)
                .map_err(|error| error.to_string()),
            None => write_user_skill(&root, &name, &description, &body).map(drop),
        };
        match saved {
            Ok(()) => json!({ "success": true, "id": name }),
            Err(error) => json!({ "success": false, "error": error }),
        }
    })
    .await
}

/// Opens the user's skill folder. A folder that cannot be made is refused; otherwise the answer is the opener's
/// message, empty on success, as shell.openPath gives.
async fn open(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let folder = app.state::<AppState>().storage.data_dir().join("skills");
    let made = folder.clone();
    if let Err(error) = blocking(move || std::fs::create_dir_all(made)).await? {
        return Ok(json!({ "success": false, "error": error.to_string() }));
    }
    let answer = match app
        .opener()
        .open_path(folder.to_string_lossy(), None::<&str>)
    {
        Ok(()) => String::new(),
        Err(error) => error.to_string(),
    };
    Ok(Value::String(answer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use draggy_tools::skills::Source;

    #[test]
    fn a_saved_skill_reads_back_and_is_not_written_over_by_a_new_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("skills");
        let folder = write_user_skill(&root, "ship-it", "Ship a\nrelease.", "# Steps\n1. Tag.")
            .expect("saved");
        let text = std::fs::read_to_string(folder.join("SKILL.md")).expect("file");
        let read = draggy_tools::skills::parse_skill(&text).expect("parses");
        assert_eq!(read.name, "ship-it");
        assert_eq!(read.description, "Ship a release.");
        assert!(read.body.starts_with("# Steps"));

        assert!(write_user_skill(&root, "ship-it", "New.", "Body").is_err());
        let after = std::fs::read_to_string(folder.join("SKILL.md")).expect("file");
        assert_eq!(after, text);
    }

    #[test]
    fn a_skill_opened_for_editing_carries_its_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = write_user_skill(dir.path(), "ship-it", "Ship it.", "Body").expect("saved");
        let text = std::fs::read_to_string(folder.join("SKILL.md")).expect("file");
        let reply = editing_reply(open_own(dir.path(), "ship-it"));
        assert_eq!(
            reply["skill"],
            json!({ "description": "Ship it.", "body": "Body", "text": text })
        );
    }

    #[test]
    fn a_skill_name_cannot_leave_the_skills_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("skills");
        for bad in [
            "",
            "../evil",
            "a/b",
            "A",
            "-x",
            "x y",
            "a\\b",
            "..",
            &"a".repeat(65),
        ] {
            assert!(write_user_skill(&root, bad, "d", "b").is_err(), "{bad}");
        }
        assert!(!dir.path().join("evil").exists());
    }

    #[test]
    fn a_skill_over_the_size_cap_or_without_a_description_is_refused() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("skills");
        let big = "x".repeat(MAX_SKILL_BYTES);
        assert!(write_user_skill(&root, "big", "d", &big).is_err());
        assert!(write_user_skill(&root, "empty", "  ", "b").is_err());
        assert!(!root.join("big").exists());
    }

    #[test]
    fn a_store_without_switches_leaves_the_defaults() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Storage::open(dir.path()).expect("open");
        assert_eq!(stored_switches(Some(&db)), Ok(BTreeMap::new()));
        db.set_value(SWITCHES.key, r#"{"a":true,"b":"yes"}"#)
            .expect("saved");
        let switches = stored_switches(Some(&db)).expect("read");
        assert_eq!(switches, BTreeMap::from([("a".to_owned(), true)]));
    }

    #[test]
    fn switches_that_cannot_be_read_turn_no_skill_on_and_are_never_saved_over() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Storage::open(dir.path()).expect("open");
        let saved = r#"{"careful":false}"#;
        db.set_value(SWITCHES.key, saved).expect("saved");
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        let cast = |kind: &str| {
            let change = format!("UPDATE kv SET value = CAST(value AS {kind})");
            other.execute_batch(&change).expect("changed");
        };
        cast("BLOB");

        assert_eq!(stored_switches(Some(&db)), Err(UNREAD));
        assert_eq!(stored_switches(None), Err(UNREAD));
        let flipped = save_switch(Some(&db), "other".to_owned(), true);
        assert_eq!(flipped, Err(UNREAD));

        cast("TEXT");
        let kept = db.get_value(SWITCHES.key).expect("read");
        assert_eq!(kept.as_deref(), Some(saved));
        save_switch(Some(&db), "other".to_owned(), true).expect("saved");
        let switches = stored_switches(Some(&db)).expect("read");
        assert!(!switches["careful"]);
        assert!(switches["other"]);
    }

    #[test]
    fn damaged_switches_leave_every_skill_off_until_it_is_switched_on() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = Storage::open(dir.path()).expect("open");
        db.set_value(SWITCHES.key, r#"{"careful":fal"#)
            .expect("damaged");

        assert_eq!(stored_switches(Some(&db)), Ok(all_off()));
        save_switch(Some(&db), "wanted".to_owned(), true).expect("saved");

        let switches = stored_switches(Some(&db)).expect("read");
        assert!(!switches[EVERY_SKILL]);
        assert!(switches["wanted"]);
        assert!(SWITCHES.kept(dir.path()).is_some());
    }

    #[test]
    fn an_unknown_skill_is_refused_in_the_shape_the_model_reads() {
        let reply = read_reply(Err(SkillError::NotFound("nope".to_owned())));
        assert_eq!(reply["success"], json!(false));
        assert_eq!(reply["error"], json!("There is no skill called \"nope\"."));
        let off = read_reply(Err(SkillError::Off("pdf".to_owned())));
        assert_eq!(off["error"], json!("The pdf skill is switched off."));
    }

    #[test]
    fn a_listing_names_each_skill_and_its_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let user = dir.path().join("skills");
        std::fs::create_dir_all(user.join("invoices")).expect("mkdir");
        std::fs::write(
            user.join("invoices").join("SKILL.md"),
            "---\nname: Invoices\ndescription: How we write an invoice.\n---\n\nBody.\n",
        )
        .expect("write");
        let roots = Roots {
            library: None,
            user: Some(user),
            project: None,
        };
        let skills = SKILLS.list(&roots, &BTreeMap::new());
        let reply = listing_reply(&skills, None);
        assert_eq!(reply["success"], json!(true));
        assert_eq!(reply["skills"][0]["id"], json!("invoices"));
        assert_eq!(reply["skills"][0]["source"], json!("user"));
        assert_eq!(reply["skills"][0]["enabled"], json!(true));
        assert_eq!(skills[0].source, Source::User);
    }

    #[test]
    fn a_file_read_carries_the_file_and_no_body() {
        let skill = Skill {
            id: "x".to_owned(),
            name: "X".to_owned(),
            description: "d".to_owned(),
            summary: "d".to_owned(),
            path: PathBuf::from("x"),
            source: Source::User,
            category: Value::Null,
            surface: draggy_tools::skills::Surface::Both,
            default_on: true,
            locked: false,
            model_invocable: true,
            enabled: true,
        };
        let read = SkillRead {
            skill: draggy_tools::skills::SkillBody {
                skill,
                body: String::new(),
                files: vec!["t.md".to_owned()],
            },
            file: Some(draggy_tools::skills::SkillFile {
                name: "t.md".to_owned(),
                content: "hi".to_owned(),
            }),
        };
        let reply = read_reply(Ok(read));
        assert_eq!(reply["skill"]["body"], json!(""));
        assert_eq!(reply["file"], json!({ "name": "t.md", "content": "hi" }));
    }

    #[test]
    fn the_library_ships_with_its_folders() {
        // A glob resource is flattened by the bundler, so each skill's SKILL.md would overwrite the last.
        let conf: Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("conf");
        let resources = &conf["bundle"]["resources"];
        assert_eq!(resources["../skills-library/"], json!("skills-library/"));
        let map = resources.as_object().expect("map");
        assert!(map.keys().all(|key| !key.contains("skills-library/*")));
    }
}
