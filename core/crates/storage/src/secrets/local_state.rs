//! `Local State` in the user data folder, the file Chromium and Electron read the `os_crypt` key from.
//! Only a missing key is written; an existing key is never replaced, or every stored secret would be lost.

use std::io::ErrorKind;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value};
use zeroize::Zeroizing;

use super::{ReadOnlyError, dpapi};
use crate::held::{Disk, Files, wait_out};

const FILE: &str = "Local State";
const PREFIX: &[u8] = b"DPAPI";
const KEY_LEN: usize = 32;

/// Returns the 32-byte AES key, creating and DPAPI-wrapping it first if Local State has none.
pub fn load_or_create(dir: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    load_or_create_with(&Disk, dir)
}

fn load_or_create_with(files: &dyn Files, dir: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let path = dir.join(FILE);
    let mut root = read_root(files, &path)?;

    if let Some(wrapped) = encrypted_key(&root)? {
        return unwrap_key(&wrapped);
    }

    let mut fresh = Zeroizing::new([0u8; KEY_LEN]);
    getrandom::fill(fresh.as_mut_slice()).map_err(|_| "no randomness for the key".to_string())?;
    let wrapped =
        dpapi::protect(fresh.as_slice()).map_err(|_| "DPAPI could not wrap the key".to_string())?;

    let mut blob = PREFIX.to_vec();
    blob.extend_from_slice(&wrapped);
    let os_crypt = root
        .entry("os_crypt")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "Local State has a non-object os_crypt".to_string())?;
    os_crypt.insert("encrypted_key".into(), Value::String(STANDARD.encode(blob)));
    write_root(&path, &root)?;

    Ok(fresh)
}

/// Returns the AES key without writing: a missing file or a file with no key is an error naming it.
pub fn load(dir: &Path) -> Result<Zeroizing<[u8; KEY_LEN]>, ReadOnlyError> {
    let path = dir.join(FILE);
    if !path.exists() {
        return Err(ReadOnlyError::Missing(path));
    }
    let unreadable = |reason: String| ReadOnlyError::Unreadable {
        path: path.clone(),
        reason,
    };
    let wrapped = encrypted_key(&read_root(&Disk, &path).map_err(unreadable)?)
        .map_err(unreadable)?
        .ok_or_else(|| unreadable("Local State holds no os_crypt key".into()))?;
    unwrap_key(&wrapped).map_err(unreadable)
}

/// The file's object, empty only when there is no file. Any other failed read is an error, or a new key would
/// replace the one in it.
fn read_root(files: &dyn Files, path: &Path) -> Result<Map<String, Value>, String> {
    let text = match wait_out(files, || files.read(path)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Map::new()),
        Err(error) => return Err(format!("Local State could not be read: {error}")),
    };
    match serde_json::from_slice::<Value>(&text) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err("Local State is not a JSON object".into()),
    }
}

/// The base64 key from `os_crypt.encrypted_key`, or `None` when the file has no key yet.
fn encrypted_key(root: &Map<String, Value>) -> Result<Option<String>, String> {
    let Some(os_crypt) = root.get("os_crypt") else {
        return Ok(None);
    };
    let os_crypt = os_crypt
        .as_object()
        .ok_or_else(|| "Local State has a non-object os_crypt".to_string())?;
    match os_crypt.get("encrypted_key") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err("Local State has a non-string encrypted_key".into()),
    }
}

fn unwrap_key(encoded: &str) -> Result<Zeroizing<[u8; KEY_LEN]>, String> {
    let blob = STANDARD
        .decode(encoded)
        .map_err(|_| "Local State key is not base64".to_string())?;
    let wrapped = blob
        .strip_prefix(PREFIX)
        .ok_or_else(|| "Local State key has no DPAPI prefix".to_string())?;
    let raw =
        dpapi::unprotect(wrapped).map_err(|_| "DPAPI could not unwrap the key".to_string())?;
    let key: [u8; KEY_LEN] = raw
        .as_slice()
        .try_into()
        .map_err(|_| "the unwrapped key is not 32 bytes".to_string())?;
    Ok(Zeroizing::new(key))
}

/// Writes through a uniquely named temp file so a crash or a second writer cannot leave a half-written Local State.
fn write_root(path: &Path, root: &Map<String, Value>) -> Result<(), String> {
    let text =
        serde_json::to_string(root).map_err(|_| "Local State could not be encoded".to_string())?;
    super::write_private_atomic(path, text.as_bytes())
        .map_err(|error| format!("Local State could not be written: {error}"))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::held::testing::HeldFiles;

    #[test]
    fn a_read_that_fails_once_gives_the_saved_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let files = HeldFiles::default();
        let first = load_or_create_with(&files, dir.path()).expect("create");
        files.hold_reads(1);

        let again = load_or_create_with(&files, dir.path()).expect("read");

        assert_eq!(again.as_slice(), first.as_slice());
    }

    #[test]
    fn a_read_that_never_works_makes_no_new_key() {
        let dir = tempfile::tempdir().expect("tempdir");
        let files = HeldFiles::default();
        load_or_create_with(&files, dir.path()).expect("create");
        let before = fs::read(dir.path().join(FILE)).expect("file");
        files.hold_reads(usize::MAX);

        assert!(load_or_create_with(&files, dir.path()).is_err());

        assert_eq!(fs::read(dir.path().join(FILE)).expect("file"), before);
    }

    #[test]
    fn creates_a_key_once_and_keeps_other_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(
            dir.path().join(FILE),
            r#"{"browser":{"enabled_labs":["x"]},"os_crypt":{"other":1}}"#,
        )
        .expect("seed");

        let first = load_or_create(dir.path()).expect("create");
        let second = load_or_create(dir.path()).expect("reuse");

        assert_eq!(first.as_slice(), second.as_slice());
        let root: Value =
            serde_json::from_str(&fs::read_to_string(dir.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(root["browser"]["enabled_labs"][0], "x");
        assert_eq!(root["os_crypt"]["other"], 1);
        assert!(root["os_crypt"]["encrypted_key"].is_string());
    }

    #[test]
    fn reads_a_key_written_in_the_electron_layout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let key = [9u8; KEY_LEN];
        let mut blob = PREFIX.to_vec();
        blob.extend(dpapi::protect(&key).expect("protect"));
        let text = format!(
            r#"{{"os_crypt":{{"encrypted_key":"{}"}}}}"#,
            STANDARD.encode(blob)
        );
        fs::write(dir.path().join(FILE), text).expect("seed");

        assert_eq!(load_or_create(dir.path()).expect("read").as_slice(), &key);
    }

    #[test]
    fn refuses_a_non_object_file_rather_than_overwriting_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join(FILE), "[1,2]").expect("seed");

        assert!(load_or_create(dir.path()).is_err());
        assert_eq!(fs::read_to_string(dir.path().join(FILE)).unwrap(), "[1,2]");
    }
}
