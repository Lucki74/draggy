//! Key-value settings. Values are text; Electron-era builds stored JSON in them, and so does this crate.

use rusqlite::{OptionalExtension, params};

use crate::{Storage, StorageError};

impl Storage {
    pub fn get_value(&self, key: &str) -> Result<Option<String>, StorageError> {
        let conn = self.lock()?;
        conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(StorageError::from)
    }

    pub fn set_value(&self, key: &str, value: &str) -> Result<(), StorageError> {
        self.write("setValue", |conn| {
            conn.execute(
                "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }
}

/// Reads one value from `draggy.db` under `user_data` without creating, migrating or locking anything for writing.
/// `None` when the file, the table or the key is missing.
pub fn read_value(user_data: &std::path::Path, key: &str) -> Option<String> {
    let conn = open_to_read(user_data)?;
    conn.query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
    .ok()
    .flatten()
}

/// The app's database for a program that only reads it. None when there is none.
pub(crate) fn open_to_read(user_data: &std::path::Path) -> Option<rusqlite::Connection> {
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    rusqlite::Connection::open_with_flags(user_data.join("draggy.db"), flags).ok()
}
