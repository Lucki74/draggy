//! The window colour before the page paints, chosen from the saved theme.
//! A hardcoded dark one flashed every light-theme launch.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;

/// `--surface-canvas` in src/index.css, for each theme.
const BACKGROUND_LIGHT: [u8; 3] = [0xf5, 0xf7, 0xf9];
const BACKGROUND_DARK: [u8; 3] = [0x0e, 0x10, 0x12];

/// The colour themes of src/app/themes.ts: name, whether it is dark, canvas.
const COLOR_THEMES: [(&str, bool, [u8; 3]); 16] = [
    ("black", true, [0x00, 0x00, 0x00]),
    ("graphite", true, [0x1c, 0x1c, 0x1e]),
    ("midnight", true, [0x0b, 0x10, 0x20]),
    ("fjord", true, [0x1b, 0x23, 0x2e]),
    ("ocean", true, [0x04, 0x19, 0x1d]),
    ("forest", true, [0x0d, 0x17, 0x11]),
    ("plum", true, [0x17, 0x0f, 0x1f]),
    ("wine", true, [0x1c, 0x0c, 0x11]),
    ("cocoa", true, [0x1a, 0x13, 0x0e]),
    ("white", false, [0xfa, 0xfa, 0xfa]),
    ("paper", false, [0xf8, 0xf3, 0xe7]),
    ("sand", false, [0xf3, 0xe9, 0xdd]),
    ("mint", false, [0xeb, 0xf6, 0xef]),
    ("sky", false, [0xe8, 0xf2, 0xfb]),
    ("rose", false, [0xfc, 0xef, 0xf1]),
    ("lavender", false, [0xf1, 0xee, 0xfb]),
];

/// The key the renderer saves its settings JSON under.
pub(crate) const SETTINGS_KEY: &str = "draggy_settings";

/// The key the renderer saves its zoom factor under.
pub(crate) const ZOOM_KEY: &str = "draggy_zoom";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeSetting {
    Light,
    Dark,
    /// The canvas by day and by night.
    System {
        light: [u8; 3],
        dark: [u8; 3],
    },
    Color {
        dark: bool,
        canvas: [u8; 3],
    },
}

fn color_theme(name: &str) -> Option<(bool, [u8; 3])> {
    COLOR_THEMES
        .iter()
        .find(|(id, ..)| *id == name)
        .map(|&(_, dark, canvas)| (dark, canvas))
}

/// The theme in the saved settings JSON. No settings means a new install, which follows the system.
pub fn theme_setting(raw_settings: Option<&str>) -> ThemeSetting {
    let settings = raw_settings
        .filter(|raw| !raw.is_empty())
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
    let saved = |key: &str| settings.as_ref().and_then(|s| s.get(key)?.as_str());
    // The theme last chosen for one side, if it is one of that side.
    let canvas = |key: &str, side: bool, plain: [u8; 3]| match saved(key).and_then(color_theme) {
        Some((dark, canvas)) if dark == side => canvas,
        _ => plain,
    };
    match saved("theme") {
        Some("light") => ThemeSetting::Light,
        Some("dark") => ThemeSetting::Dark,
        name => match name.and_then(color_theme) {
            Some((dark, canvas)) => ThemeSetting::Color { dark, canvas },
            None => ThemeSetting::System {
                light: canvas("lightTheme", false, BACKGROUND_LIGHT),
                dark: canvas("darkTheme", true, BACKGROUND_DARK),
            },
        },
    }
}

/// True when the resolved theme is dark.
pub fn resolved_dark(setting: ThemeSetting, system_is_dark: bool) -> bool {
    match setting {
        ThemeSetting::System { .. } => system_is_dark,
        ThemeSetting::Light => false,
        ThemeSetting::Dark => true,
        ThemeSetting::Color { dark, .. } => dark,
    }
}

/// RGB of the canvas colour for the setting.
pub fn background_for(setting: ThemeSetting, system_is_dark: bool) -> [u8; 3] {
    match setting {
        ThemeSetting::Light => BACKGROUND_LIGHT,
        ThemeSetting::Dark => BACKGROUND_DARK,
        ThemeSetting::Color { canvas, .. } => canvas,
        ThemeSetting::System { light, dark } => {
            if system_is_dark {
                dark
            } else {
                light
            }
        }
    }
}

/// Reads one saved value from `draggy.db` without writing: the file may not exist yet, or be
/// open in an Electron build. Anything unreadable counts as not saved.
fn saved_value(db: &Path, key: &str) -> Option<String> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
        row.get::<_, String>(0)
    })
    .optional()
    .ok()
    .flatten()
}

pub fn saved_settings(db: &Path) -> Option<String> {
    saved_value(db, SETTINGS_KEY)
}

/// The zoom to open the window at. The limits are those of the renderer's `zoom.ts`.
pub fn saved_zoom(db: &Path) -> Option<f64> {
    let zoom: f64 = saved_value(db, ZOOM_KEY)?.parse().ok()?;
    (0.5..=3.0).contains(&zoom).then_some(zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYSTEM: ThemeSetting = ThemeSetting::System {
        light: BACKGROUND_LIGHT,
        dark: BACKGROUND_DARK,
    };

    #[test]
    fn no_or_broken_settings_follow_the_system() {
        assert_eq!(theme_setting(None), SYSTEM);
        assert_eq!(theme_setting(Some("")), SYSTEM);
        assert_eq!(theme_setting(Some("{not json")), SYSTEM);
        assert_eq!(theme_setting(Some(r#"{"theme":"neon"}"#)), SYSTEM);
        assert_eq!(theme_setting(Some(r#"{"theme":3}"#)), SYSTEM);
    }

    #[test]
    fn reads_the_saved_theme() {
        assert_eq!(
            theme_setting(Some(r#"{"theme":"light"}"#)),
            ThemeSetting::Light
        );
        assert_eq!(
            theme_setting(Some(r#"{"theme":"dark"}"#)),
            ThemeSetting::Dark
        );
        assert_eq!(theme_setting(Some(r#"{"theme":"system"}"#)), SYSTEM);
    }

    #[test]
    fn a_color_theme_keeps_its_own_canvas() {
        let paper = theme_setting(Some(r#"{"theme":"paper"}"#));
        assert_eq!(background_for(paper, true), [0xf8, 0xf3, 0xe7]);
        assert!(!resolved_dark(paper, true));
        let midnight = theme_setting(Some(r#"{"theme":"midnight"}"#));
        assert_eq!(background_for(midnight, false), [0x0b, 0x10, 0x20]);
        assert!(resolved_dark(midnight, false));
    }

    #[test]
    fn matching_the_system_keeps_the_theme_chosen_for_each_side() {
        let raw = r#"{"theme":"system","lightTheme":"white","darkTheme":"black"}"#;
        let both = theme_setting(Some(raw));
        assert_eq!(background_for(both, false), [0xfa, 0xfa, 0xfa]);
        assert_eq!(background_for(both, true), [0x00, 0x00, 0x00]);
        let swapped = r#"{"theme":"system","lightTheme":"black","darkTheme":"neon"}"#;
        assert_eq!(theme_setting(Some(swapped)), SYSTEM);
    }

    #[test]
    fn picks_the_canvas_colour() {
        assert_eq!(background_for(ThemeSetting::Light, true), BACKGROUND_LIGHT);
        assert_eq!(background_for(ThemeSetting::Dark, false), BACKGROUND_DARK);
        assert_eq!(background_for(SYSTEM, true), BACKGROUND_DARK);
        assert_eq!(background_for(SYSTEM, false), BACKGROUND_LIGHT);
    }

    #[test]
    fn reads_the_saved_zoom_and_opens_at_full_size_without_a_usable_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("draggy.db");
        assert_eq!(saved_zoom(&db), None);

        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        for (saved, zoom) in [("1.3", Some(1.3)), ("0", None), ("NaN", None), ("", None)] {
            conn.execute(
                "INSERT OR REPLACE INTO kv VALUES (?1, ?2)",
                [ZOOM_KEY, saved],
            )
            .unwrap();
            assert_eq!(saved_zoom(&db), zoom, "{saved}");
        }
    }

    #[test]
    fn reads_settings_from_the_kv_table_and_tolerates_a_missing_db() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("draggy.db");
        assert_eq!(saved_settings(&db), None);

        let conn = Connection::open(&db).unwrap();
        conn.execute_batch("CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT)")
            .unwrap();
        conn.execute(
            "INSERT INTO kv VALUES (?1, ?2)",
            [SETTINGS_KEY, r#"{"theme":"light"}"#],
        )
        .unwrap();
        drop(conn);
        assert_eq!(saved_settings(&db).as_deref(), Some(r#"{"theme":"light"}"#));
    }
}
