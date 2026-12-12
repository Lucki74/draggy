//! `draggy acp --setup`: asks how draggy acp reaches a model, saves a provider's API key encrypted in the app's
//! keystore, and writes `acp.json`. Safe while the app runs, since key saves take the keystore's lock.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_storage::secrets::{open_saved_keys, set_saved_field, write_private_atomic};
use zeroize::Zeroizing;

use crate::connect::{self, APP, CONFIG_FILE, SavedConfig};

const KEY_FIELD: &str = "apiKey";
const STOPPED: &str = "Setup stopped before it finished. Nothing was changed.";

/// Where the wizard saves a key and asks whether one is saved. Tests bring their own.
pub(crate) trait SavedKeyStore {
    fn has_key(&self, owner: &str) -> bool;
    fn save_key(&self, owner: &str, key: &str) -> Result<(), String>;
}

/// The app's `secrets.bin` in its data folder.
struct AppKeys<'a>(&'a Path);

impl SavedKeyStore for AppKeys<'_> {
    fn has_key(&self, owner: &str) -> bool {
        open_saved_keys(self.0)
            .ok()
            .and_then(|keys| keys.field(owner, KEY_FIELD))
            .is_some_and(|key| !key.is_empty())
    }

    fn save_key(&self, owner: &str, key: &str) -> Result<(), String> {
        set_saved_field(self.0, owner, KEY_FIELD, key)
    }
}

/// What the wizard talks through. `hidden` reads a secret with echo off; without it a secret is read as a line.
pub(crate) struct Terminal<'a> {
    pub input: &'a mut dyn BufRead,
    pub output: &'a mut dyn Write,
    pub hidden: Option<&'a dyn Fn() -> io::Result<String>>,
}

impl Terminal<'_> {
    fn say(&mut self, text: &str) -> Result<(), String> {
        writeln!(self.output, "{text}").map_err(|error| format!("Could not write: {error}"))
    }

    fn prompt(&mut self, text: &str) -> Result<(), String> {
        write!(self.output, "{text}")
            .and_then(|()| self.output.flush())
            .map_err(|error| format!("Could not write: {error}"))
    }

    fn line(&mut self, into: &mut String) -> Result<(), String> {
        match self.input.read_line(into) {
            Ok(0) => Err(STOPPED.to_owned()),
            Ok(_) => Ok(()),
            Err(error) => Err(format!("Could not read the answer: {error}")),
        }
    }

    fn ask(&mut self, text: &str) -> Result<String, String> {
        self.prompt(text)?;
        let mut answer = String::new();
        self.line(&mut answer)?;
        Ok(answer.trim().to_owned())
    }

    fn ask_secret(&mut self, text: &str) -> Result<Zeroizing<String>, String> {
        self.prompt(text)?;
        let typed = match self.hidden {
            Some(read) => Zeroizing::new(read().map_err(|error| match error.kind() {
                io::ErrorKind::UnexpectedEof => STOPPED.to_owned(),
                _ => format!("Could not read the key: {error}"),
            })?),
            None => {
                let mut line = Zeroizing::new(String::with_capacity(256));
                self.line(&mut line)?;
                line
            }
        };
        Ok(Zeroizing::new(typed.trim().to_owned()))
    }
}

/// Runs the wizard on this terminal and the app's data folder.
pub(crate) fn run() -> ExitCode {
    let Some(data) = connect::data_dir() else {
        eprintln!("draggy: Could not find the Draggy app's data folder.");
        return ExitCode::FAILURE;
    };
    let stdin = io::stdin();
    let typing = stdin.is_terminal();
    let hidden = || rpassword::read_password();
    let mut input = stdin.lock();
    let mut output = io::stdout().lock();
    let mut terminal = Terminal {
        input: &mut input,
        output: &mut output,
        hidden: typing.then_some(&hidden as &dyn Fn() -> io::Result<String>),
    };
    match run_wizard(&data, &Catalog::bundled(), &mut terminal, &AppKeys(&data)) {
        Ok(_) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("draggy: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Asks, saves the key if one was typed, then writes `acp.json`. Nothing is written before the last answer.
pub(crate) fn run_wizard(
    data: &Path,
    catalog: &Catalog,
    terminal: &mut Terminal<'_>,
    keys: &dyn SavedKeyStore,
) -> Result<SavedConfig, String> {
    terminal.say("Set up draggy acp. Keys are saved encrypted in the Draggy app's keystore.")?;
    terminal.say("")?;
    terminal.say("How should draggy acp reach a model?")?;
    terminal.say("  1. Draggy app (local models via Settings > API)")?;
    terminal.say("  2. Provider (API key or local server)")?;
    let config = loop {
        match terminal.ask("Choose 1 or 2: ")?.as_str() {
            "1" | "app" => break app_setup(data, terminal)?,
            "2" | "provider" => break provider_setup(data, catalog, terminal, keys)?,
            _ => terminal.say("Type 1 or 2.")?,
        }
    };
    let path = data.join(CONFIG_FILE);
    let text = serde_json::to_vec_pretty(&config)
        .map_err(|error| format!("Could not encode {CONFIG_FILE}: {error}"))?;
    write_private_atomic(&path, &text)
        .map_err(|error| format!("Could not write {}: {error}", path.display()))?;
    let model = config.model.as_deref().unwrap_or("the app's default model");
    let provider = config.provider.as_deref().unwrap_or(APP);
    terminal.say(&format!(
        "Saved {}. draggy acp now uses {provider} with {model}.",
        path.display()
    ))?;
    Ok(config)
}

fn app_setup(data: &Path, terminal: &mut Terminal<'_>) -> Result<SavedConfig, String> {
    let model = terminal.ask("Model (Enter for the app's default): ")?;
    if !connect::api_server(data).enabled {
        terminal.say("The app's local API is off. In Draggy, open Settings > API and turn on \"Serve an OpenAI-compatible API on this computer\".")?;
    }
    Ok(SavedConfig {
        provider: Some(APP.to_owned()),
        model: (!model.is_empty()).then_some(model),
        base_url: None,
    })
}

fn provider_setup(
    data: &Path,
    catalog: &Catalog,
    terminal: &mut Terminal<'_>,
    keys: &dyn SavedKeyStore,
) -> Result<SavedConfig, String> {
    let choices: Vec<&CatalogEntry> = catalog
        .entries()
        .iter()
        .filter(|entry| connect::reachable(entry))
        .collect();
    terminal.say("Providers:")?;
    for (index, entry) in choices.iter().enumerate() {
        terminal.say(&format!("  {}. {}: {}", index + 1, entry.id, entry.name))?;
    }
    let entry = loop {
        let answer = terminal.ask("Provider (number or id): ")?;
        let by_number = answer
            .parse::<usize>()
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| choices.get(index));
        match by_number.or_else(|| choices.iter().find(|entry| entry.id == answer)) {
            Some(entry) => break *entry,
            None => terminal.say(&format!(
                "There is no provider `{answer}`. Type a number from the list or a provider id."
            ))?,
        }
    };

    let base_url = if entry.base_url.is_empty() {
        Some(loop {
            let url = terminal.ask("Base URL (starts with http:// or https://): ")?;
            if url.starts_with("http://") || url.starts_with("https://") {
                break url;
            }
            terminal.say("The address must start with http:// or https://.")?;
        })
    } else {
        None
    };

    let owner = connect::key_owner(Some(data), catalog, &entry.id);
    let mut key = None;
    if entry.auth != "none" {
        let saved = keys.has_key(&owner);
        let optional = entry.key_optional == Some(true);
        let hint = match (saved, optional) {
            (true, _) => " (Enter keeps the saved key)",
            (false, true) => " (optional, Enter for none)",
            (false, false) => "",
        };
        loop {
            let typed = terminal.ask_secret(&format!("API key for {}{hint}: ", entry.name))?;
            if !typed.is_empty() {
                key = Some(typed);
                break;
            }
            if saved || optional {
                break;
            }
            terminal.say(&format!("{} needs an API key.", entry.name))?;
        }
    }

    let model = match entry.default_models.first() {
        Some(default) => {
            let typed = terminal.ask(&format!("Model (Enter for {default}): "))?;
            if typed.is_empty() {
                default.clone()
            } else {
                typed
            }
        }
        None => loop {
            let typed = terminal.ask("Model: ")?;
            if !typed.is_empty() {
                break typed;
            }
            terminal.say("Type the id of a model this provider serves.")?;
        },
    };

    if let Some(key) = key {
        keys.save_key(&owner, &key)?;
        terminal.say("Saved the API key, encrypted, in the Draggy app's keystore.")?;
    }
    Ok(SavedConfig {
        provider: Some(entry.id.clone()),
        model: Some(model),
        base_url,
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use serde_json::{Value, json};

    use super::*;

    /// Keys kept in memory, so a test sees exactly what the wizard saved.
    #[derive(Default)]
    struct MemoryKeys(RefCell<BTreeMap<String, String>>);

    impl MemoryKeys {
        fn with(owner: &str, key: &str) -> Self {
            let keys = Self::default();
            keys.0.borrow_mut().insert(owner.to_owned(), key.to_owned());
            keys
        }

        fn saved(&self) -> BTreeMap<String, String> {
            self.0.borrow().clone()
        }
    }

    impl SavedKeyStore for MemoryKeys {
        fn has_key(&self, owner: &str) -> bool {
            self.0.borrow().contains_key(owner)
        }

        fn save_key(&self, owner: &str, key: &str) -> Result<(), String> {
            self.0.borrow_mut().insert(owner.to_owned(), key.to_owned());
            Ok(())
        }
    }

    struct Ran {
        result: Result<SavedConfig, String>,
        shown: String,
        written: Option<Value>,
    }

    fn wizard_with(
        data: &Path,
        answers: &str,
        keys: &MemoryKeys,
        hidden: Option<&dyn Fn() -> io::Result<String>>,
    ) -> Ran {
        let mut input = answers.as_bytes();
        let mut output = Vec::new();
        let mut terminal = Terminal {
            input: &mut input,
            output: &mut output,
            hidden,
        };
        let result = run_wizard(data, &Catalog::bundled(), &mut terminal, keys);
        let shown = String::from_utf8(output).expect("utf-8");
        assert!(!shown.contains(['\u{2013}', '\u{2014}']), "{shown}");
        let written = std::fs::read_to_string(data.join(CONFIG_FILE))
            .ok()
            .map(|text| serde_json::from_str(&text).expect("acp.json is JSON"));
        Ran {
            result,
            shown,
            written,
        }
    }

    fn wizard(data: &Path, answers: &str, keys: &MemoryKeys) -> Ran {
        wizard_with(data, answers, keys, None)
    }

    fn save_value(data: &Path, key: &str, value: &Value) {
        draggy_storage::Storage::open(data)
            .expect("storage")
            .set_value(key, &value.to_string())
            .expect("saved");
    }

    #[test]
    fn the_app_needs_no_key_and_says_where_to_turn_its_api_on() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        let ran = wizard(data.path(), "1\n\n", &keys);
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(ran.written, Some(json!({"provider": "app"})));
        assert!(ran.shown.contains("Settings > API"), "{}", ran.shown);
        assert!(keys.saved().is_empty());
        assert!(!data.path().join("secrets.bin").exists());

        save_value(data.path(), "apiServer", &json!({"enabled": true}));
        let ran = wizard(data.path(), "app\nqwen\n", &keys);
        assert_eq!(
            ran.written,
            Some(json!({"provider": "app", "model": "qwen"}))
        );
        assert!(!ran.shown.contains("is off"), "{}", ran.shown);
    }

    #[test]
    fn a_cloud_provider_saves_its_key_and_never_shows_it() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        let ran = wizard(data.path(), "2\nopenai\nsk-secret-0001\n\n", &keys);
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(
            ran.written,
            Some(json!({"provider": "openai", "model": "gpt-5.5"}))
        );
        assert_eq!(keys.saved()["provider:openai"], "sk-secret-0001");
        assert!(!ran.shown.contains("sk-secret-0001"), "{}", ran.shown);
        assert!(ran.shown.contains("  1. openai: OpenAI"), "{}", ran.shown);
        assert!(!ran.shown.contains("chatgpt"), "{}", ran.shown);

        let ran = wizard(data.path(), "provider\n2\nsk-ant-0002\nclaude-x\n", &keys);
        assert_eq!(
            ran.written,
            Some(json!({"provider": "anthropic", "model": "claude-x"}))
        );
        assert_eq!(keys.saved()["provider:anthropic"], "sk-ant-0002");
    }

    #[test]
    fn a_key_typed_at_a_terminal_comes_from_the_hidden_reader() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        let hidden = || Ok("sk-hidden-0003\n".to_owned());
        let ran = wizard_with(data.path(), "2\nopenai\ngpt-x\n", &keys, Some(&hidden));
        assert_eq!(
            ran.written,
            Some(json!({"provider": "openai", "model": "gpt-x"}))
        );
        assert_eq!(keys.saved()["provider:openai"], "sk-hidden-0003");

        let closed = || Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        let other = tempfile::tempdir().expect("temp dir");
        let ran = wizard_with(other.path(), "2\nopenai\n", &keys, Some(&closed));
        assert_eq!(ran.result.err().as_deref(), Some(STOPPED));
        assert_eq!(ran.written, None);
    }

    #[test]
    fn a_custom_server_asks_for_its_address_and_a_model_until_given() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        let answers = "2\ncustom\nftp://x.test\nhttp://10.0.0.5:8000/v1\n\n\nteam-model\n";
        let ran = wizard(data.path(), answers, &keys);
        assert_eq!(
            ran.written,
            Some(json!({
                "provider": "custom", "model": "team-model", "baseUrl": "http://10.0.0.5:8000/v1",
            }))
        );
        assert!(
            ran.shown.contains("must start with http://"),
            "{}",
            ran.shown
        );
        assert!(
            ran.shown.contains("(optional, Enter for none)"),
            "{}",
            ran.shown
        );
        assert!(keys.saved().is_empty());
    }

    #[test]
    fn a_local_server_asks_for_neither_address_nor_key() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        let ran = wizard(data.path(), "2\nollama\nllama3\n", &keys);
        assert_eq!(
            ran.written,
            Some(json!({"provider": "ollama", "model": "llama3"}))
        );
        assert!(!ran.shown.contains("API key for"), "{}", ran.shown);
        assert!(!ran.shown.contains("Base URL"), "{}", ran.shown);
    }

    #[test]
    fn enter_keeps_a_saved_key_and_a_required_key_is_asked_again() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::with("provider:openai", "sk-kept");
        let ran = wizard(data.path(), "2\nopenai\n\n\n", &keys);
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert!(
            ran.shown.contains("Enter keeps the saved key"),
            "{}",
            ran.shown
        );
        assert_eq!(keys.saved()["provider:openai"], "sk-kept");

        let ran = wizard(data.path(), "3\n2\nnope\n0\nxai\n\nsk-xai\n\n", &keys);
        assert_eq!(
            ran.written,
            Some(json!({"provider": "xai", "model": "grok-4.7"}))
        );
        assert!(ran.shown.contains("Type 1 or 2."), "{}", ran.shown);
        assert!(ran.shown.contains("no provider `nope`"), "{}", ran.shown);
        assert!(ran.shown.contains("no provider `0`"), "{}", ran.shown);
        assert!(ran.shown.contains("xAI needs an API key."), "{}", ran.shown);
        assert_eq!(keys.saved()["provider:xai"], "sk-xai");
    }

    #[test]
    fn a_provider_added_in_the_app_gets_the_key_in_its_active_slot() {
        let data = tempfile::tempdir().expect("temp dir");
        save_value(
            data.path(),
            "providers",
            &json!({"instances": [{
                "id": "openai-2", "type": "openai", "label": "Work", "enabled": true,
                "activeKey": "k2", "extraKeys": [{"id": "k2", "label": "Work"}],
            }]}),
        );
        let keys = MemoryKeys::default();
        let ran = wizard(data.path(), "2\nopenai\nsk-work\n\n", &keys);
        assert!(ran.result.is_ok(), "{:?}", ran.result);
        assert_eq!(keys.saved()["provider:openai-2#k2"], "sk-work");
    }

    #[test]
    fn stopping_early_changes_nothing() {
        let data = tempfile::tempdir().expect("temp dir");
        let keys = MemoryKeys::default();
        for answers in ["", "2\n", "2\nopenai\n", "2\nopenai\nsk-late\n", "1\n"] {
            let ran = wizard(data.path(), answers, &keys);
            assert_eq!(ran.result.err().as_deref(), Some(STOPPED), "{answers:?}");
            assert_eq!(ran.written, None, "{answers:?}");
        }
        assert!(keys.saved().is_empty());
    }
}
