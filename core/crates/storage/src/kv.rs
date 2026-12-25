//! Key-value settings. Values are text; Electron-era builds stored JSON in them, and so does this crate.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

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

/// `try_read_value` for a caller that can go on without the value: a database it cannot read holds none.
pub fn read_value(user_data: &Path, key: &str) -> Option<String> {
    try_read_value(user_data, key).ok().flatten()
}

/// Reads one value from `draggy.db` under `user_data` without creating, migrating or locking anything for writing.
/// `None` when the file, the table or the key is missing.
pub fn try_read_value(user_data: &Path, key: &str) -> Result<Option<String>, StorageError> {
    let Some(conn) = open_to_read(user_data, "kv")? else {
        return Ok(None);
    };
    let value = conn
        .query_row("SELECT value FROM kv WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value)
}

/// The app's database for a program that only reads `table`. None when either is missing. SQLite waits a few seconds
/// for another program's lock before a read fails.
pub(crate) fn open_to_read(
    user_data: &Path,
    table: &str,
) -> Result<Option<Connection>, StorageError> {
    let path = user_data.join("draggy.db");
    if !path.try_exists()? {
        return Ok(None);
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    let there: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )?;
    Ok(there.then_some(conn))
}
