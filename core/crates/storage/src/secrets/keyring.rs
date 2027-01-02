//! Places outside the data folder that can hold the key of `secrets.bin`. Linux has one today, the desktop's
//! keyring. Another system gets one by implementing `Keyring` and naming it in `system_keyring`.

use zeroize::Zeroizing;

/// A keyring's answer when it does not give out the key. "There is no entry" and "I cannot tell" stay two answers:
/// neither may lead to a new key, but only the second can pass by itself.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyringError {
    #[error("the keyring has no entry for it")]
    NoEntry,
    #[error("the keyring is locked")]
    Locked,
    #[error("the keyring could not be reached ({0})")]
    Unreachable(String),
    #[error("the keyring returned something else under its name")]
    WrongKey,
}

/// Whether this system has a keyring that Draggy uses.
pub const HAS_KEYRING: bool = cfg!(target_os = "linux");

/// Holds keys by name. Each call answers within seconds, unless it asks the user.
pub trait Keyring {
    fn read(&self, entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError>;

    /// Stores the key, over an older one of the same name.
    fn write(&self, entry: &str, secret: &[u8]) -> Result<(), KeyringError>;
}

/// Whether a keyring may open its own window to be unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Never,
    User,
}

/// For systems without a keyring of their own here, and for tests: it holds nothing and takes nothing.
pub struct NoKeyring;

impl Keyring for NoKeyring {
    fn read(&self, _entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError> {
        Err(KeyringError::Unreachable("not used on this system".into()))
    }

    fn write(&self, _entry: &str, _secret: &[u8]) -> Result<(), KeyringError> {
        Err(KeyringError::Unreachable("not used on this system".into()))
    }
}

/// The keyring of this system.
#[cfg(target_os = "linux")]
pub fn system_keyring(ask: Ask) -> impl Keyring {
    super::linux_keyring::LinuxKeyring::new(ask)
}

/// The keyring of this system.
#[cfg(not(target_os = "linux"))]
pub fn system_keyring(_ask: Ask) -> impl Keyring {
    NoKeyring
}
