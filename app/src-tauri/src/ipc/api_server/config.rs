//! The saved settings of the API server. Settings that could not be read are an error, never the defaults, so nothing
//! is saved over them.

use draggy_api::server::DEFAULT_PORT;
use draggy_api::settings::ApiSettings;
use draggy_storage::Storage;
use serde_json::{Value, json};

use crate::ipc::aside::API_SERVER;

pub const UNREAD: &str = "Draggy could not read the API server's settings. Try again.";
pub const NOT_SAVED: &str = "Draggy could not save the API server's settings.";

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub port: u16,
    /// Plain requests go to the model alone instead of the agent.
    pub model_mode: bool,
    /// Everything else the settings page sets, applied per request.
    pub settings: ApiSettings,
}

impl Default for Config {
    fn default() -> Self {
        Self::from_value(&Value::Null)
    }
}

impl Config {
    fn from_value(value: &Value) -> Self {
        Self {
            enabled: value["enabled"].as_bool().unwrap_or(false),
            port: port_from(value.get("port")),
            model_mode: value["mode"] == "model",
            settings: ApiSettings::from_value(value),
        }
    }

    pub fn mode(&self) -> &'static str {
        if self.model_mode { "model" } else { "agent" }
    }

    fn to_value(&self) -> Value {
        let mut value = self.settings.to_value();
        value["enabled"] = json!(self.enabled);
        value["port"] = json!(self.port);
        value["mode"] = json!(self.mode());
        value
    }

    /// These settings with the fields `input` names. The rest stays.
    fn patched(&self, input: &Value) -> Self {
        Self {
            enabled: input["enabled"].as_bool().unwrap_or(self.enabled),
            port: input
                .get("port")
                .map_or(self.port, |port| port_from(Some(port))),
            model_mode: input["mode"]
                .as_str()
                .map_or(self.model_mode, |mode| mode == "model"),
            settings: self.settings.patched(input),
        }
    }
}

pub fn read(db: Option<&Storage>) -> Result<Config, &'static str> {
    let saved = API_SERVER
        .read(db.ok_or(UNREAD)?)
        .map_err(|_| UNREAD)?
        .and_then(|text| serde_json::from_str(&text).ok());
    Ok(Config::from_value(&saved.unwrap_or(Value::Null)))
}

/// Saves the fields `input` names. After a failure the saved settings are as they were.
pub fn change(db: Option<&Storage>, input: &Value) -> Result<(), &'static str> {
    let changed = read(db)?.patched(input).to_value().to_string();
    db.ok_or(NOT_SAVED)?
        .set_value(API_SERVER.key, &changed)
        .map_err(|_| NOT_SAVED)
}

/// A port in the user range, or the default when the value is missing or outside it.
fn port_from(value: Option<&Value>) -> u16 {
    value
        .and_then(Value::as_u64)
        .filter(|port| (1024..=65535).contains(port))
        .map_or(DEFAULT_PORT, |port| port as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = r#"{"enabled":true,"port":18080,"aliases":{"gpt-4o":"qwen3"}}"#;

    /// A database with saved settings, and a second connection that can get in the way.
    fn open(saved: &str) -> (tempfile::TempDir, Storage, rusqlite::Connection) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Storage::open(dir.path()).expect("open");
        db.set_value(API_SERVER.key, saved).expect("saved");
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        (dir, db, other)
    }

    #[test]
    fn keeps_only_user_range_ports() {
        assert_eq!(port_from(Some(&json!(8080))), 8080);
        assert_eq!(port_from(Some(&json!(80))), DEFAULT_PORT);
        assert_eq!(port_from(Some(&json!(70000))), DEFAULT_PORT);
        assert_eq!(port_from(Some(&json!("8080"))), DEFAULT_PORT);
        assert_eq!(port_from(None), DEFAULT_PORT);
    }

    #[test]
    fn a_change_keeps_the_settings_it_does_not_name() {
        let (_dir, db, _other) = open(SAVED);

        change(Some(&db), &json!({"mode": "model"})).expect("saved");

        let config = read(Some(&db)).expect("read");
        assert!(config.enabled && config.model_mode);
        assert_eq!(config.port, 18080);
        assert_eq!(config.settings.aliases["gpt-4o"], "qwen3");
    }

    #[test]
    fn settings_that_cannot_be_read_now_are_never_saved_over() {
        let (_dir, db, other) = open(SAVED);
        let cast = |kind: &str| {
            let change = format!("UPDATE kv SET value = CAST(value AS {kind})");
            other.execute_batch(&change).expect("changed");
        };
        cast("BLOB");

        assert_eq!(read(Some(&db)), Err(UNREAD));
        assert_eq!(change(Some(&db), &json!({"port": 19090})), Err(UNREAD));

        cast("TEXT");
        let config = read(Some(&db)).expect("read");
        assert!(config.enabled);
        assert_eq!(config.port, 18080);
        assert_eq!(read(None), Err(UNREAD));
    }

    #[test]
    fn a_change_that_cannot_be_saved_is_an_error() {
        let (_dir, db, other) = open(SAVED);
        let refuse =
            "CREATE TRIGGER refuse BEFORE UPDATE ON kv BEGIN SELECT RAISE(ABORT, 'full'); END";
        other.execute_batch(refuse).expect("trigger");

        assert_eq!(change(Some(&db), &json!({"port": 19090})), Err(NOT_SAVED));

        assert_eq!(read(Some(&db)).expect("read").port, 18080);
    }

    #[test]
    fn damaged_settings_are_kept_in_a_file_and_the_server_stays_off() {
        let (dir, db, _other) = open(r#"{"enabled":true,"port":18"#);

        let config = read(Some(&db)).expect("read");

        assert_eq!(config, Config::default());
        assert!(!config.enabled);
        let kept = API_SERVER.kept(dir.path()).expect("kept");
        let text = std::fs::read_to_string(kept).expect("file");
        assert_eq!(text, r#"{"enabled":true,"port":18"#);
    }
}
