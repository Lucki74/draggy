//! The AES key for `secrets.bin` on systems without DPAPI.
//! A random secret lives in `secrets.key` next to `secrets.bin`, readable by the user only, or in the system's
//! keyring, and then `secrets.key` is a short text that names the entry. The AES key is the SHA-256 of that secret
//! and the machine's id, so a copy of the data folder opens on no other machine.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::Path;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::held::{Disk, wait_out};

use super::keyring::{Ask, Keyring, KeyringError, NoKeyring, system_keyring};
use super::{
    KeyError, ReadOnlyError, WindowsVault, lock_store, read_saved_keys, write_private_atomic,
};

const FILE: &str = "secrets.key";
const SECRET_LEN: usize = 32;
const CONTEXT: &[u8] = b"draggy secrets.bin key v1";
/// Opens the text left in `secrets.key` when the secret is in the keyring. The entry's name follows.
const MOVED: &str = "The key is in the system keyring as ";
const ENTRY_CONTEXT: &[u8] = b"draggy secrets.key entry v1";
const ENTRY_LEN: usize = 32;
// Older versions take any file of exactly this length for the secret itself and refuse every other.
const _: () = assert!(MOVED.len() + ENTRY_LEN > SECRET_LEN);

/// What `secrets.key` holds.
enum KeyFile {
    Missing,
    Secret(Zeroizing<Vec<u8>>),
    /// The keyring has the secret, under this name.
    Moved(String),
}

/// Where the secret for `secrets.bin` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyPlace {
    Nowhere,
    File,
    Keyring,
}

/// The 32-byte key for `user_data`, creating `secrets.key` on first use. `ask` says whether a locked keyring may ask
/// the user.
pub fn load_or_create(user_data: &Path, ask: Ask) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    load_or_create_with(user_data, &machine_id()?, &system_keyring(ask))
}

/// The key for `user_data` on the machine named `machine`, with no keyring.
pub fn load_or_create_for(
    user_data: &Path,
    machine: &str,
) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    load_or_create_with(user_data, machine, &NoKeyring)
}

/// The key for `user_data` on the machine named `machine`, with the secret in `secrets.key` or in `keyring`.
pub fn load_or_create_with(
    user_data: &Path,
    machine: &str,
    keyring: &impl Keyring,
) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    let secret = match read_or_create_secret(user_data)? {
        KeyFile::Moved(entry) => secret_in(keyring, &entry)?,
        KeyFile::Secret(secret) => secret,
        KeyFile::Missing => return Err(KeyError::File(format!("{FILE} could not be created"))),
    };
    Ok(derive(&secret, machine))
}

/// Where the secret for `user_data` is now. An unreadable `secrets.key` counts as a file.
pub fn place(user_data: &Path) -> KeyPlace {
    match read_file(&user_data.join(FILE)) {
        Ok(KeyFile::Missing) => KeyPlace::Nowhere,
        Ok(KeyFile::Moved(_)) => KeyPlace::Keyring,
        Ok(KeyFile::Secret(_)) | Err(_) => KeyPlace::File,
    }
}

/// Moves the secret from `secrets.key` into the keyring. After an error it is still in the file, or already moved.
pub fn move_to_keyring(user_data: &Path, ask: Ask) -> Result<KeyPlace, KeyError> {
    move_to(user_data, &machine_id()?, &system_keyring(ask), |_| Ok(()))
}

/// Writes the secret back into `secrets.key`. The keyring keeps its entry, which the next move reuses.
pub fn move_to_file(user_data: &Path, ask: Ask) -> Result<KeyPlace, KeyError> {
    back_to_file(user_data, &system_keyring(ask))
}

/// `move_to_keyring` for a given machine and keyring.
pub fn move_to_keyring_with(
    user_data: &Path,
    machine: &str,
    keyring: &impl Keyring,
) -> Result<KeyPlace, KeyError> {
    move_to(user_data, machine, keyring, |_| Ok(()))
}

/// The steps of a move, in order. The secret leaves the file only with the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Written,
    ReadBack,
    StoreOpened,
    Replaced,
}

/// Moves the secret, calling `after` between the steps so that a test can stop there.
fn move_to(
    user_data: &Path,
    machine: &str,
    keyring: &impl Keyring,
    after: impl Fn(Step) -> Result<(), KeyError>,
) -> Result<KeyPlace, KeyError> {
    let path = user_data.join(FILE);
    let KeyFile::Secret(secret) = read_file(&path)? else {
        return Ok(place(user_data));
    };
    // A keyring that is locked or silent is found out here, before anyone waits for the lock.
    match keyring.read(&entry_of(&secret)) {
        Ok(_) | Err(KeyringError::NoEntry | KeyringError::WrongKey) => {}
        Err(error) => return Err(error.into()),
    }
    let _lock = lock_store(user_data).map_err(|error| file_error("locked", &error))?;
    let KeyFile::Secret(secret) = read_file(&path)? else {
        return Ok(place(user_data));
    };
    let entry = entry_of(&secret);
    keyring.write(&entry, &secret)?;
    after(Step::Written)?;
    if *secret_in(keyring, &entry)? != *secret {
        return Err(KeyringError::WrongKey.into());
    }
    after(Step::ReadBack)?;
    match read_saved_keys(user_data, WindowsVault::new(derive(&secret, machine))) {
        Ok(_) | Err(ReadOnlyError::Missing(_)) => {}
        Err(error) => return Err(KeyError::File(error.to_string())),
    }
    after(Step::StoreOpened)?;
    write_private_atomic(&path, format!("{MOVED}{entry}\n").as_bytes())
        .map_err(|error| file_error("replaced", &error))?;
    after(Step::Replaced)?;
    sync_folder(user_data).map_err(|error| file_error("replaced", &error))?;
    Ok(KeyPlace::Keyring)
}

/// `move_to_file` for a given keyring.
pub fn back_to_file(user_data: &Path, keyring: &impl Keyring) -> Result<KeyPlace, KeyError> {
    let path = user_data.join(FILE);
    // Asked before the lock is taken, as the user may take a while to unlock the keyring.
    let KeyFile::Moved(entry) = read_file(&path)? else {
        return Ok(place(user_data));
    };
    let secret = secret_in(keyring, &entry)?;
    let _lock = lock_store(user_data).map_err(|error| file_error("locked", &error))?;
    match read_file(&path)? {
        KeyFile::Moved(now) if now == entry => {}
        _ => return Ok(place(user_data)),
    }
    write_private_atomic(&path, &secret)
        .and_then(|()| sync_folder(user_data))
        .map_err(|error| file_error("replaced", &error))?;
    Ok(KeyPlace::File)
}

/// The secret the keyring holds as `entry`. The name is made from the secret, so any other bytes are noticed.
fn secret_in(keyring: &impl Keyring, entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError> {
    let secret = keyring.read(entry)?;
    if secret.len() == SECRET_LEN && entry_of(&secret) == entry {
        Ok(secret)
    } else {
        Err(KeyringError::WrongKey)
    }
}

/// The name the keyring knows a secret by. It tells nothing about the secret.
fn entry_of(secret: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(ENTRY_CONTEXT);
    hash.update(secret);
    let mut name = hex::encode(hash.finalize());
    name.truncate(ENTRY_LEN);
    name
}

/// Makes a rename in the folder last through a power cut. Windows has no such call and needs none.
fn sync_folder(folder: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(folder)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = folder;
    Ok(())
}

fn file_error(what: &str, error: &io::Error) -> KeyError {
    KeyError::File(format!("{FILE} could not be {what}: {}", error.kind()))
}

/// The key for `user_data` without creating anything or asking the user, for callers that only read the saved keys.
pub fn load(user_data: &Path) -> Result<Zeroizing<[u8; 32]>, ReadOnlyError> {
    let secret = read_existing_secret(user_data, &system_keyring(Ask::Never))?;
    let machine = machine_id().map_err(|reason| ReadOnlyError::Unreadable {
        path: user_data.join(FILE),
        reason,
    })?;
    Ok(derive(&secret, &machine))
}

/// The key for `user_data` on the machine named `machine`, without creating anything.
pub fn load_for(user_data: &Path, machine: &str) -> Result<Zeroizing<[u8; 32]>, ReadOnlyError> {
    load_with(user_data, machine, &NoKeyring)
}

/// `load_for` with the secret in `secrets.key` or in `keyring`.
pub fn load_with(
    user_data: &Path,
    machine: &str,
    keyring: &impl Keyring,
) -> Result<Zeroizing<[u8; 32]>, ReadOnlyError> {
    Ok(derive(&read_existing_secret(user_data, keyring)?, machine))
}

/// The key from the stored secret and the machine id.
pub fn derive(secret: &[u8], machine: &str) -> Zeroizing<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(CONTEXT);
    hash.update((machine.len() as u64).to_be_bytes());
    hash.update(machine.as_bytes());
    hash.update(secret);
    Zeroizing::new(hash.finalize().into())
}

fn read_file(path: &Path) -> Result<KeyFile, String> {
    match wait_out(&Disk, || fs::read(path)) {
        Ok(bytes) if bytes.len() == SECRET_LEN => Ok(KeyFile::Secret(Zeroizing::new(bytes))),
        // Never replace a damaged secret: what secrets.bin holds would be lost with it.
        Ok(bytes) => entry_in(&bytes)
            .map(KeyFile::Moved)
            .ok_or_else(|| format!("{FILE} is damaged")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(KeyFile::Missing),
        Err(error) => Err(format!("{FILE} could not be read: {}", error.kind())),
    }
}

/// The entry's name in the text that `secrets.key` holds after a move.
fn entry_in(text: &[u8]) -> Option<String> {
    let entry = std::str::from_utf8(text)
        .ok()?
        .strip_prefix(MOVED)?
        .trim_end();
    (entry.len() == ENTRY_LEN && entry.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| entry.to_owned())
}

fn read_existing_secret(
    user_data: &Path,
    keyring: &impl Keyring,
) -> Result<Zeroizing<Vec<u8>>, ReadOnlyError> {
    let path = user_data.join(FILE);
    match read_file(&path) {
        Ok(KeyFile::Secret(secret)) => Ok(secret),
        Ok(KeyFile::Moved(entry)) => Ok(secret_in(keyring, &entry)?),
        Ok(KeyFile::Missing) => Err(ReadOnlyError::Missing(path)),
        Err(reason) => Err(ReadOnlyError::Unreadable { path, reason }),
    }
}

/// What `secrets.key` holds, after making a new secret when there is no such file.
fn read_or_create_secret(user_data: &Path) -> Result<KeyFile, String> {
    let path = user_data.join(FILE);
    let found = read_file(&path)?;
    if !matches!(found, KeyFile::Missing) {
        return Ok(found);
    }
    fs::create_dir_all(user_data).map_err(|e| format!("data folder: {}", e.kind()))?;
    let mut secret = Zeroizing::new(vec![0u8; SECRET_LEN]);
    getrandom::fill(&mut secret).map_err(|_| "no random source".to_owned())?;
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut suffix).map_err(|_| "no random source".to_owned())?;
    let temp = user_data.join(format!("{FILE}.tmp.{}", hex::encode(suffix)));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let wrote = options.open(&temp).and_then(|mut file| {
        file.write_all(&secret)?;
        file.sync_all()
    });
    if let Err(error) = wrote {
        drop(fs::remove_file(&temp));
        return Err(format!("{FILE} could not be written: {}", error.kind()));
    }
    // Publish atomically without overwriting: another concurrent start never sees a 0-byte secrets.key.
    let linked = fs::hard_link(&temp, &path);
    drop(fs::remove_file(&temp));
    match linked {
        Ok(()) => Ok(KeyFile::Secret(secret)),
        // Another start published a complete key first: use that one.
        Err(error) if error.kind() == ErrorKind::AlreadyExists => read_or_create_secret(user_data),
        Err(error) => Err(format!("{FILE} could not be created: {}", error.kind())),
    }
}

/// The hardware UUID that macOS gives every Mac.
#[cfg(target_os = "macos")]
fn machine_id() -> Result<String, String> {
    let args = ["-rd1", "-c", "IOPlatformExpertDevice"].map(str::to_owned);
    let output = draggy_tools::spawn::output_blocking("/usr/sbin/ioreg", &args)
        .map_err(|e| format!("ioreg could not run: {}", e.kind()))?;
    platform_uuid(&String::from_utf8_lossy(&output.stdout))
        .ok_or_else(|| "this Mac reports no hardware UUID".to_owned())
}

/// The id systemd or D-Bus writes once per install.
#[cfg(target_os = "linux")]
fn machine_id() -> Result<String, String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|path| linux_machine_id(&std::fs::read_to_string(path).ok()?))
        .ok_or_else(|| "this system has no machine id".to_owned())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn machine_id() -> Result<String, String> {
    Err("Saving keys is not available on this system yet".to_owned())
}

/// A machine-id file's value: 32 hex digits on one line.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn linux_machine_id(text: &str) -> Option<String> {
    let id = text.trim();
    (id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}

/// The value of `"IOPlatformUUID" = "..."` in ioreg's output.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn platform_uuid(ioreg: &str) -> Option<String> {
    ioreg.lines().find_map(|line| {
        let rest = line.trim().strip_prefix("\"IOPlatformUUID\"")?;
        let value = rest
            .trim_start()
            .strip_prefix('=')?
            .trim()
            .trim_matches('"');
        (!value.is_empty()).then(|| value.to_owned())
    })
}

#[cfg(test)]
mod move_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_depends_on_both_the_secret_and_the_machine() {
        let secret = [7u8; 32];
        let key = derive(&secret, "machine-a");
        assert_eq!(*key, *derive(&secret, "machine-a"));
        assert_ne!(*key, *derive(&secret, "machine-b"));
        assert_ne!(*key, *derive(&[8u8; 32], "machine-a"));
    }

    #[test]
    fn the_secret_is_made_once_and_then_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let KeyFile::Secret(first) = read_or_create_secret(dir.path()).expect("create") else {
            panic!("no secret was made");
        };
        let KeyFile::Secret(again) = read_or_create_secret(dir.path()).expect("read") else {
            panic!("the secret was not kept");
        };
        assert_eq!(first.len(), SECRET_LEN);
        assert_eq!(*first, *again);
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_secret() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        read_or_create_secret(dir.path()).expect("create");
        let mode = fs::metadata(dir.path().join(FILE))
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_damaged_secret_is_refused_and_left_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join(FILE), b"short").expect("write");
        assert!(read_or_create_secret(dir.path()).is_err());
        assert_eq!(fs::read(dir.path().join(FILE)).expect("read"), b"short");
    }

    #[test]
    fn reads_the_linux_machine_id() {
        assert_eq!(
            linux_machine_id("4C4C4544004A3910804CB4C04F394E32\n").as_deref(),
            Some("4c4c4544004a3910804cb4c04f394e32")
        );
        assert_eq!(linux_machine_id(""), None);
        assert_eq!(linux_machine_id("uninitialized\n"), None);
    }

    #[test]
    fn reads_the_uuid_from_ioreg_output() {
        let ioreg = "+-o J316sAP  <class IOPlatformExpertDevice>\n    {\n      \"IOPlatformSerialNumber\" = \"X\"\n      \"IOPlatformUUID\" = \"0A1B2C3D-0000-1111-2222-333344445555\"\n    }\n";
        assert_eq!(
            platform_uuid(ioreg).as_deref(),
            Some("0A1B2C3D-0000-1111-2222-333344445555")
        );
        assert_eq!(platform_uuid("nothing here"), None);
    }

    #[test]
    fn concurrent_first_starts_share_one_complete_key() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().expect("tempdir");
            let keys: Vec<[u8; 32]> = std::thread::scope(|scope| {
                let path = dir.path();
                let handles: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(move || *load_or_create_for(path, "machine-a").expect("key"))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| handle.join().expect("thread"))
                    .collect()
            });
            for key in &keys[1..] {
                assert_eq!(key, &keys[0]);
            }
        }
    }
}
