//! What remote access keeps in `remote.json`: the relay, whether it is on, and the paired devices. A file that could
//! not be read is never taken for an empty list, and never saved over.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_remote::host::Device;
use draggy_remote::pairing::DEFAULT_RELAY;
use draggy_storage::held::{Files, wait_out, without_waiting};
use draggy_storage::secrets::write_private_atomic_with;
use serde::{Deserialize, Serialize};

pub const UNREAD: &str = "Draggy could not read the remote access settings. Try again.";
pub const UNSAVED: &str =
    "Draggy could not save the remote access settings. The changes last until you quit.";

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// The user's own relay, or empty for the default one.
    #[serde(default)]
    pub relay: String,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub devices: Vec<Device>,
}

impl Config {
    pub fn is_on(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// Before there was a default relay, clearing the address turned remote access off. Keep it off for someone who
    /// did that and still has devices listed.
    fn migrated(mut self) -> Self {
        if self.enabled.is_none() {
            self.enabled = Some(!self.relay.is_empty() || self.devices.is_empty());
        }
        if self.relay == DEFAULT_RELAY {
            self.relay.clear();
        }
        self
    }
}

/// The file is there and could not be read, so nothing is known about the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread;

/// The settings, read on first use and saved when they change.
pub struct Saved {
    files: &'static dyn Files,
    config: Option<Config>,
    /// The last read failed after a full wait, so the next ones try once.
    given_up: bool,
    /// The file is behind the settings, so each use tries to save them again.
    unsaved: bool,
}

impl Saved {
    pub const fn new(files: &'static dyn Files) -> Self {
        Self {
            files,
            config: None,
            given_up: false,
            unsaved: false,
        }
    }

    /// Whether the last changes would be lost on quitting.
    pub fn is_unsaved(&self) -> bool {
        self.unsaved
    }

    /// Reads or changes the settings. Nothing is changed when they could not be read.
    pub fn with<T>(
        &mut self,
        path: &Path,
        change: impl FnOnce(&mut Config) -> T,
    ) -> Result<T, Unread> {
        let mut config = match self.config.take() {
            Some(config) => config,
            None => self.read(path)?,
        };
        let before = serde_json::to_string_pretty(&config).ok();
        let out = change(&mut config);
        let after = serde_json::to_string_pretty(&config).ok();
        self.config = Some(config);
        if (self.unsaved || before != after)
            && let Some(text) = after
        {
            self.save(path, &text);
        }
        Ok(out)
    }

    fn read(&mut self, path: &Path) -> Result<Config, Unread> {
        let files = self.files;
        let read = || wait_out(files, || files.read(path));
        let bytes = if self.given_up {
            without_waiting(read)
        } else {
            read()
        };
        self.given_up = false;
        match bytes {
            Ok(bytes) => match serde_json::from_slice::<Config>(&bytes) {
                Ok(config) => Ok(config.migrated()),
                // Damaged settings are kept beside the new ones, as they may still be repaired.
                Err(_) => {
                    tracing::warn!(target: "remote", "the settings are damaged, so they are set aside");
                    self.set_aside(path).map_err(|_| Unread)?;
                    Ok(Config::default())
                }
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(_) => {
                self.given_up = true;
                Err(Unread)
            }
        }
    }

    fn set_aside(&self, path: &Path) -> io::Result<()> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".unreadable-{stamp}"));
        let aside = PathBuf::from(name);
        wait_out(self.files, || self.files.rename(path, &aside))
    }

    fn save(&mut self, path: &Path, text: &str) {
        let files = self.files;
        let write = || write_private_atomic_with(files, path, text.as_bytes());
        let written = if self.unsaved {
            without_waiting(write)
        } else {
            write()
        };
        self.unsaved = written.is_err();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Files that another program holds for this many reads and renames. `usize::MAX` never lets one through.
    #[derive(Default)]
    struct Held {
        reads: AtomicUsize,
        renames: AtomicUsize,
    }

    fn call(left: &AtomicUsize) -> io::Result<()> {
        match left.load(Ordering::SeqCst) {
            0 => return Ok(()),
            usize::MAX => {}
            count => left.store(count - 1, Ordering::SeqCst),
        }
        Err(io::ErrorKind::PermissionDenied.into())
    }

    impl Files for Held {
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            call(&self.reads)?;
            fs::read(path)
        }

        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            call(&self.renames)?;
            fs::rename(from, to)
        }

        fn held(&self, error: &io::Error) -> bool {
            error.kind() == io::ErrorKind::PermissionDenied
        }
    }

    const ONE_DEVICE: &str = r#"{
  "relay": "",
  "enabled": true,
  "devices": [{"id":"d1","name":"Phone","key":"k","pairedAt":1,"lastSeen":null}]
}"#;

    struct Fixture {
        _dir: tempfile::TempDir,
        path: PathBuf,
        files: &'static Held,
        saved: Saved,
    }

    fn fixture(text: &str) -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("remote.json");
        fs::write(&path, text).expect("written");
        let files: &'static Held = Box::leak(Box::default());
        Fixture {
            _dir: dir,
            path,
            files,
            saved: Saved::new(files),
        }
    }

    fn ids(config: &mut Config) -> Vec<String> {
        config.devices.iter().map(|one| one.id.clone()).collect()
    }

    #[test]
    fn a_list_held_for_one_read_is_still_found() {
        let mut one = fixture(ONE_DEVICE);
        one.files.reads.store(1, Ordering::SeqCst);

        assert_eq!(one.saved.with(&one.path, ids), Ok(vec!["d1".to_owned()]));
    }

    #[test]
    fn a_list_that_cannot_be_read_is_never_saved_over() {
        let mut one = fixture(ONE_DEVICE);
        one.files.reads.store(usize::MAX, Ordering::SeqCst);

        for _ in 0..2 {
            let changed = one
                .saved
                .with(&one.path, |config| config.enabled = Some(false));
            assert_eq!(changed, Err(Unread));
        }
        assert_eq!(fs::read_to_string(&one.path).expect("file"), ONE_DEVICE);

        one.files.reads.store(0, Ordering::SeqCst);
        assert_eq!(one.saved.with(&one.path, ids), Ok(vec!["d1".to_owned()]));
    }

    #[test]
    fn a_change_that_could_not_be_saved_is_kept_and_saved_with_the_next_use() {
        let mut one = fixture(ONE_DEVICE);
        one.files.renames.store(usize::MAX, Ordering::SeqCst);

        let changed = one.saved.with(&one.path, |config| config.devices.clear());

        assert_eq!(changed, Ok(()));
        assert!(one.saved.is_unsaved());
        assert_eq!(one.saved.with(&one.path, ids), Ok(Vec::new()));
        assert_eq!(fs::read_to_string(&one.path).expect("file"), ONE_DEVICE);

        one.files.renames.store(0, Ordering::SeqCst);
        assert_eq!(one.saved.with(&one.path, ids), Ok(Vec::new()));
        assert!(!one.saved.is_unsaved());
        assert_eq!(Saved::new(one.files).with(&one.path, ids), Ok(Vec::new()));
    }

    #[test]
    fn a_save_held_for_one_rename_goes_through() {
        let mut one = fixture(ONE_DEVICE);
        one.files.renames.store(1, Ordering::SeqCst);

        assert_eq!(
            one.saved.with(&one.path, |config| config.devices.clear()),
            Ok(())
        );

        assert!(!one.saved.is_unsaved());
        assert_eq!(Saved::new(one.files).with(&one.path, ids), Ok(Vec::new()));
    }

    #[test]
    fn damaged_settings_are_set_aside_and_not_saved_over() {
        let mut one = fixture("{\"devices\": [");
        one.files.renames.store(usize::MAX, Ordering::SeqCst);
        assert_eq!(one.saved.with(&one.path, ids), Err(Unread));
        assert_eq!(
            fs::read_to_string(&one.path).expect("file"),
            "{\"devices\": ["
        );

        one.files.renames.store(0, Ordering::SeqCst);
        assert_eq!(one.saved.with(&one.path, ids), Ok(Vec::new()));

        let folder = one.path.parent().expect("folder");
        let kept: Vec<String> = fs::read_dir(folder)
            .expect("folder")
            .filter_map(|entry| fs::read_to_string(entry.ok()?.path()).ok())
            .collect();
        assert_eq!(kept, ["{\"devices\": ["]);
    }

    #[test]
    fn a_missing_file_is_an_empty_list() {
        let mut one = fixture("{}");
        fs::remove_file(&one.path).expect("removed");

        assert_eq!(one.saved.with(&one.path, ids), Ok(Vec::new()));
        assert_eq!(one.saved.with(&one.path, |config| config.is_on()), Ok(true));
    }

    /// The first use gives up after seven reads, and each later try reads once.
    #[tokio::test(start_paused = true)]
    async fn a_list_held_at_the_start_is_found_by_a_later_try() {
        use crate::ipc::again::{Changes, Start, tries};
        use std::sync::{Arc, Mutex};

        let mut one = fixture(ONE_DEVICE);
        one.files.reads.store(9, Ordering::SeqCst);
        assert_eq!(one.saved.with(&one.path, ids), Err(Unread));
        let found = Arc::new(Mutex::new(Vec::new()));

        let (seen, saved, path) = (Arc::clone(&found), Mutex::new(one.saved), one.path.clone());
        let changes = Changes::new();
        tries(&changes, changes.note(), move || {
            let read = saved.lock().expect("saved").with(&path, ids);
            seen.lock().expect("seen").push(read.clone());
            read.map_or(Start::Unread, |_| Start::Settled)
        })
        .await;

        let found = found.lock().expect("found");
        assert_eq!(
            *found,
            [Err(Unread), Err(Unread), Ok(vec!["d1".to_owned()])]
        );
        assert_eq!(fs::read_to_string(&one.path).expect("file"), ONE_DEVICE);
    }
}
