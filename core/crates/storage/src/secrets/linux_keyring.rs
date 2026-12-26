//! The desktop's keyring through the Secret Service on D-Bus, as GNOME Keyring, KWallet and KeePassXC offer it.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use secret_service::{Collection, EncryptionType, Error, SecretService};
use zeroize::Zeroizing;

use super::keyring::{Ask, Keyring, KeyringError};

/// How long a keyring may stay silent.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long the user has to answer the keyring's own window.
const PATIENCE_WITH_USER: Duration = Duration::from_secs(120);
const LABEL: &str = "Draggy saved keys";

pub struct LinuxKeyring {
    ask: Ask,
}

impl LinuxKeyring {
    pub fn new(ask: Ask) -> Self {
        Self { ask }
    }

    /// Runs `task` to its end on a thread of its own, since callers may be on an async runtime already.
    fn run<T, F>(&self, task: impl FnOnce() -> F + Send) -> Result<T, KeyringError>
    where
        T: Send,
        F: Future<Output = Result<T, KeyringError>>,
    {
        let patience = match self.ask {
            Ask::Never => PATIENCE,
            Ask::User => PATIENCE_WITH_USER,
        };
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .map_err(|error| KeyringError::Unreachable(error.to_string()))?;
                    runtime.block_on(async {
                        tokio::time::timeout(patience, task())
                            .await
                            .unwrap_or_else(|_| Err(KeyringError::Unreachable("no answer".into())))
                    })
                })
                .join()
                .unwrap_or_else(|_| Err(KeyringError::Unreachable("it failed".into())))
        })
    }
}

impl Keyring for LinuxKeyring {
    fn read(&self, entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError> {
        let ask = self.ask;
        self.run(move || read(ask, entry))
    }

    fn write(&self, entry: &str, secret: &[u8]) -> Result<(), KeyringError> {
        let ask = self.ask;
        self.run(move || write(ask, entry, secret))
    }
}

async fn read(ask: Ask, entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError> {
    let service = connect().await?;
    let mut found = service.search_items(names(entry)).await.map_err(answer)?;
    if found.unlocked.is_empty() && found.locked.is_empty() {
        // Some keyrings do not show what a locked one holds, so "nothing found" counts only for an open one.
        match service.get_default_collection().await {
            Ok(keyring) if keyring.is_locked().await.map_err(answer)? => {
                open(&keyring, ask).await?;
                found = service.search_items(names(entry)).await.map_err(answer)?;
            }
            Ok(_) | Err(Error::NoResult) => return Err(KeyringError::NoEntry),
            Err(error) => return Err(answer(error)),
        }
    }
    let item = match (found.unlocked.first(), found.locked.first()) {
        (Some(item), _) => item,
        (None, Some(item)) => {
            if ask == Ask::Never {
                return Err(KeyringError::Locked);
            }
            item.unlock().await.map_err(answer)?;
            item
        }
        (None, None) => return Err(KeyringError::NoEntry),
    };
    let text = Zeroizing::new(item.get_secret().await.map_err(answer)?);
    hex::decode(text.as_slice())
        .map(Zeroizing::new)
        .map_err(|_| KeyringError::WrongKey)
}

async fn write(ask: Ask, entry: &str, secret: &[u8]) -> Result<(), KeyringError> {
    let service = connect().await?;
    let keyring = match service.get_default_collection().await {
        // This one lasts only until the user signs out.
        Ok(keyring) if keyring.collection_path.as_str().ends_with("/session") => {
            return Err(KeyringError::Unreachable("no lasting keyring".into()));
        }
        Ok(keyring) => keyring,
        Err(Error::NoResult) => {
            return Err(KeyringError::Unreachable("no default keyring".into()));
        }
        Err(error) => return Err(answer(error)),
    };
    if keyring.is_locked().await.map_err(answer)? {
        open(&keyring, ask).await?;
    }
    // Hex, because some keyrings keep only text.
    let text = Zeroizing::new(hex::encode(secret));
    keyring
        .create_item(LABEL, names(entry), text.as_bytes(), true, "text/plain")
        .await
        .map(drop)
        .map_err(answer)
}

async fn open(keyring: &Collection<'_>, ask: Ask) -> Result<(), KeyringError> {
    match ask {
        Ask::Never => Err(KeyringError::Locked),
        Ask::User => keyring.unlock().await.map_err(answer),
    }
}

async fn connect<'a>() -> Result<SecretService<'a>, KeyringError> {
    SecretService::connect(EncryptionType::Dh)
        .await
        .map_err(answer)
}

/// What the entry is found by.
fn names(entry: &str) -> HashMap<&str, &str> {
    HashMap::from([("application", "draggy"), ("draggy-key", entry)])
}

fn answer(error: Error) -> KeyringError {
    match error {
        // A dismissed window leaves the keyring locked.
        Error::Locked | Error::Prompt => KeyringError::Locked,
        Error::Zbus(ref inner) if inner.to_string().contains("Secret.Error.IsLocked") => {
            KeyringError::Locked
        }
        other => KeyringError::Unreachable(other.to_string()),
    }
}
