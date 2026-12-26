//! Saved keys opened for reading only, for headless callers. Opening never creates the data
//! folder, `secrets.key`, `Local State` or `secrets.bin`, and never sets an unreadable store aside.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{Cache, KeyringError, ReadFailure, STORE_FILE, SecretStore, SecretVault, WindowsVault};

/// Why the saved keys could not be read. Each names the file it tried, never a stored value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadOnlyError {
    #[error("{} does not exist", .0.display())]
    Missing(PathBuf),
    #[error("{} could not be read: {reason}", path.display())]
    Unreadable { path: PathBuf, reason: String },
    #[error("the key is kept in the system keyring, and {0}")]
    Keyring(#[from] KeyringError),
}

/// The saved keys as one read found them. Nothing here writes, and later changes to the files are not seen.
pub struct SavedKeys {
    cache: Cache,
}

impl SavedKeys {
    /// Everything held for one owner, read as `SecretStore::get` reads it.
    pub fn get(&self, owner: &str) -> Value {
        self.cache.get(owner)
    }

    /// The text of `field` under `owner`, if one is stored.
    pub fn field(&self, owner: &str, field: &str) -> Option<String> {
        self.get(owner).get(field)?.as_str().map(str::to_owned)
    }

    /// The owners that hold at least one stored field, in file order.
    pub fn owners(&self) -> Vec<String> {
        self.cache.owners()
    }
}

/// Reads the saved keys in `user_data` under this machine's key, as the app's keystore saved them.
pub fn open_saved_keys(user_data: &Path) -> Result<SavedKeys, ReadOnlyError> {
    // The store comes first, so an empty folder names `secrets.bin` rather than the key file.
    let store = user_data.join(STORE_FILE);
    if !store.exists() {
        return Err(ReadOnlyError::Missing(store));
    }
    #[cfg(windows)]
    let key = super::local_state::load(user_data)?;
    #[cfg(not(windows))]
    let key = super::key_file::load(user_data)?;
    read_saved_keys(user_data, WindowsVault::new(key))
}

/// Reads `secrets.bin` in `user_data` once with `vault`, without writing or moving it.
pub fn read_saved_keys<V: SecretVault>(
    user_data: &Path,
    vault: V,
) -> Result<SavedKeys, ReadOnlyError> {
    let store = SecretStore::new(user_data, vault);
    let path = store.path().to_path_buf();
    if !store.available() {
        return Err(ReadOnlyError::Unreadable {
            path,
            reason: "the keystore is not available".into(),
        });
    }
    match store.read() {
        Ok(cache) => Ok(SavedKeys { cache }),
        Err(ReadFailure::Read(error)) if error.kind() == ErrorKind::NotFound => {
            Err(ReadOnlyError::Missing(path))
        }
        Err(failure) => Err(ReadOnlyError::Unreadable {
            path,
            reason: failure.to_string(),
        }),
    }
}
