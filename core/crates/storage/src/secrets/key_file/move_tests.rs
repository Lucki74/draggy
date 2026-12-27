//! Moving the secret into a keyring and back, stopped at every step, with keyrings that fail in every way, and from
//! several processes at once. The keyring here is a folder, so that processes can share it.

use std::cell::Cell;
use std::path::PathBuf;

use draggy_tools::spawn::spawn_task_blocking;
use serde_json::{Map, Value};

use super::*;
use crate::secrets::SecretStore;

const MACHINE: &str = "machine-a";
const STORE: &str = "secrets.bin";

/// How the keyring answers. `Good` is one that works.
#[derive(Clone)]
enum Mood {
    Good,
    Refuses(KeyringError),
    /// It takes the secret and then hands out other bytes.
    ReturnsOther,
    /// It works for this many calls and is gone for the rest.
    FailsAfter(Cell<usize>),
}

struct FolderKeyring {
    folder: PathBuf,
    mood: Mood,
}

impl FolderKeyring {
    fn new(folder: &Path, mood: Mood) -> Self {
        fs::create_dir_all(folder).expect("keyring folder");
        Self {
            folder: folder.to_path_buf(),
            mood,
        }
    }

    fn check(&self) -> Result<(), KeyringError> {
        match &self.mood {
            Mood::Refuses(error) => Err(error.clone()),
            Mood::FailsAfter(left) if left.get() == 0 => {
                Err(KeyringError::Unreachable("gone".into()))
            }
            Mood::FailsAfter(left) => {
                left.set(left.get() - 1);
                Ok(())
            }
            Mood::Good | Mood::ReturnsOther => Ok(()),
        }
    }
}

impl Keyring for FolderKeyring {
    fn read(&self, entry: &str) -> Result<Zeroizing<Vec<u8>>, KeyringError> {
        self.check()?;
        match fs::read(self.folder.join(entry)) {
            Ok(_) if matches!(self.mood, Mood::ReturnsOther) => Ok(Zeroizing::new(vec![9; 32])),
            Ok(secret) => Ok(Zeroizing::new(secret)),
            Err(_) => Err(KeyringError::NoEntry),
        }
    }

    fn write(&self, entry: &str, secret: &[u8]) -> Result<(), KeyringError> {
        self.check()?;
        write_private_atomic(&self.folder.join(entry), secret)
            .map_err(|error| KeyringError::Unreachable(error.to_string()))
    }
}

/// A data folder with one saved key in it, and the keyring's folder beside it.
struct Home {
    root: tempfile::TempDir,
    data: PathBuf,
    secret: Vec<u8>,
}

impl Home {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let data = root.path().join("Draggy");
        let key = load_or_create_for(&data, MACHINE).expect("key");
        let mut fields = Map::new();
        fields.insert("apiKey".to_owned(), Value::from("sk-test-value"));
        assert!(SecretStore::new(&data, WindowsVault::new(key)).set("openai", &fields));
        let secret = fs::read(data.join(FILE)).expect("secret");
        Self { root, data, secret }
    }

    fn keyring(&self, mood: Mood) -> FolderKeyring {
        FolderKeyring::new(&self.root.path().join("keyring"), mood)
    }

    fn key_file(&self) -> Vec<u8> {
        fs::read(self.data.join(FILE)).expect("key file")
    }

    fn store(&self) -> Vec<u8> {
        fs::read(self.data.join(STORE)).expect("store")
    }

    fn move_with(&self, keyring: &FolderKeyring) -> Result<KeyPlace, KeyError> {
        move_to_keyring_with(&self.data, MACHINE, keyring)
    }

    /// A later start reads the saved key, for the app and for the read-only callers.
    fn assert_opens(&self, keyring: &FolderKeyring) {
        let key = load_or_create_with(&self.data, MACHINE, keyring).expect("key");
        assert_eq!(*key, *derive(&self.secret, MACHINE));
        let key = load_with(&self.data, MACHINE, keyring).expect("read-only key");
        let keys = read_saved_keys(&self.data, WindowsVault::new(key)).expect("saved keys");
        assert_eq!(
            keys.field("openai", "apiKey").as_deref(),
            Some("sk-test-value")
        );
    }
}

#[test]
fn the_secret_leaves_the_folder_and_the_saved_keys_still_open() {
    let home = Home::new();
    let store = home.store();
    let keyring = home.keyring(Mood::Good);

    assert_eq!(home.move_with(&keyring), Ok(KeyPlace::Keyring));

    assert_eq!(place(&home.data), KeyPlace::Keyring);
    for file in fs::read_dir(&home.data).expect("folder").flatten() {
        let bytes = fs::read(file.path()).expect("file");
        assert!(
            !bytes.windows(SECRET_LEN).any(|part| part == home.secret),
            "{:?} still holds the secret",
            file.file_name()
        );
    }
    assert_eq!(home.store(), store);
    home.assert_opens(&keyring);
    // A second move finds nothing to do.
    assert_eq!(home.move_with(&keyring), Ok(KeyPlace::Keyring));
    home.assert_opens(&keyring);
}

#[test]
fn a_move_stopped_after_any_step_loses_nothing_and_can_be_finished() {
    for stop in [
        Step::Written,
        Step::ReadBack,
        Step::StoreOpened,
        Step::Replaced,
    ] {
        let home = Home::new();
        let keyring = home.keyring(Mood::Good);

        let stopped = move_to(&home.data, MACHINE, &keyring, |step| {
            if step == stop {
                Err(KeyError::File("stopped".into()))
            } else {
                Ok(())
            }
        });

        assert_eq!(stopped, Err(KeyError::File("stopped".into())), "{stop:?}");
        let moved = place(&home.data) == KeyPlace::Keyring;
        assert_eq!(moved, stop == Step::Replaced, "{stop:?}");
        home.assert_opens(&keyring);
        assert_eq!(home.move_with(&keyring), Ok(KeyPlace::Keyring), "{stop:?}");
        home.assert_opens(&keyring);
    }
}

#[test]
fn a_keyring_that_returns_other_bytes_gets_no_key() {
    let home = Home::new();

    let moved = home.move_with(&home.keyring(Mood::ReturnsOther));

    assert_eq!(moved, Err(KeyringError::WrongKey.into()));
    assert_eq!(home.key_file(), home.secret);
}

#[test]
fn a_keyring_that_fails_during_the_move_gets_no_key() {
    // The first look, the write and the read back.
    for calls in 0..3 {
        let home = Home::new();

        let moved = home.move_with(&home.keyring(Mood::FailsAfter(Cell::new(calls))));

        assert_eq!(
            moved,
            Err(KeyringError::Unreachable("gone".into()).into()),
            "after {calls} calls"
        );
        assert_eq!(home.key_file(), home.secret, "after {calls} calls");
        home.assert_opens(&home.keyring(Mood::Good));
    }
}

#[test]
fn a_secret_that_does_not_open_the_saved_keys_stays_in_the_file() {
    let home = Home::new();
    let keyring = home.keyring(Mood::Good);

    let moved = move_to_keyring_with(&home.data, "machine-b", &keyring);

    assert!(matches!(moved, Err(KeyError::File(_))), "{moved:?}");
    assert_eq!(home.key_file(), home.secret);
}

#[test]
fn after_a_move_no_answer_of_the_keyring_leads_to_a_new_key() {
    let home = Home::new();
    home.move_with(&home.keyring(Mood::Good)).expect("moved");
    let (key_file, store) = (home.key_file(), home.store());
    let answers = [
        KeyringError::NoEntry,
        KeyringError::Locked,
        KeyringError::Unreachable("no answer".into()),
    ];

    for answer in answers {
        let keyring = home.keyring(Mood::Refuses(answer.clone()));

        assert_eq!(
            load_or_create_with(&home.data, MACHINE, &keyring),
            Err(KeyError::Keyring(answer.clone()))
        );
        assert_eq!(
            load_with(&home.data, MACHINE, &keyring),
            Err(ReadOnlyError::Keyring(answer.clone()))
        );
        assert_eq!(
            back_to_file(&home.data, &keyring),
            Err(KeyError::Keyring(answer))
        );
        assert_eq!(home.key_file(), key_file);
        assert_eq!(home.store(), store);
    }
    home.assert_opens(&home.keyring(Mood::Good));
}

#[test]
fn other_bytes_under_the_name_are_not_taken_for_the_key() {
    let home = Home::new();
    home.move_with(&home.keyring(Mood::Good)).expect("moved");

    let key = load_or_create_with(&home.data, MACHINE, &home.keyring(Mood::ReturnsOther));

    assert_eq!(key, Err(KeyError::Keyring(KeyringError::WrongKey)));
}

#[test]
fn the_secret_goes_back_to_the_file_and_can_move_again() {
    let home = Home::new();
    let keyring = home.keyring(Mood::Good);
    home.move_with(&keyring).expect("moved");

    assert_eq!(back_to_file(&home.data, &keyring), Ok(KeyPlace::File));

    assert_eq!(home.key_file(), home.secret);
    // The file alone is enough again, as an older version needs it.
    home.assert_opens(&home.keyring(Mood::Refuses(KeyringError::NoEntry)));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = fs::metadata(home.data.join(FILE)).expect("meta");
        assert_eq!(file.permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(home.move_with(&keyring), Ok(KeyPlace::Keyring));
    home.assert_opens(&keyring);
}

/// `read_secret` as it was before keys could move, kept here to see what an older version does with a moved key.
fn older_read_secret(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
    match fs::read(path) {
        Ok(bytes) if bytes.len() == SECRET_LEN => Ok(Some(Zeroizing::new(bytes))),
        Ok(_) => Err(format!("{FILE} is damaged")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{FILE} could not be read: {}", error.kind())),
    }
}

/// An older version makes a new key only when there is no file (`Ok(None)`), and stops at an error.
#[test]
fn an_older_version_refuses_a_moved_key_instead_of_making_a_new_one() {
    let home = Home::new();
    let keyring = home.keyring(Mood::Good);
    home.move_with(&keyring).expect("moved");
    let path = home.data.join(FILE);

    assert!(older_read_secret(&path).is_err());

    back_to_file(&home.data, &keyring).expect("back");
    let secret = older_read_secret(&path).expect("read").expect("a secret");
    assert_eq!(*secret, home.secret);
}

#[test]
fn a_text_that_names_no_entry_is_a_damaged_file() {
    for text in [
        MOVED.to_owned(),
        format!("{MOVED}abc\n"),
        format!("{MOVED}{}\n", "z".repeat(ENTRY_LEN)),
        format!("{MOVED}{} and more\n", "a".repeat(ENTRY_LEN)),
    ] {
        let home = Home::new();
        fs::write(home.data.join(FILE), &text).expect("write");

        let key = load_or_create_with(&home.data, MACHINE, &home.keyring(Mood::Good));

        assert_eq!(key, Err(KeyError::File(format!("{FILE} is damaged"))));
        assert_eq!(home.key_file(), text.as_bytes());
    }
}

const CHILD: &str = "DRAGGY_TEST_MOVE_ROOT";

/// Runs only as the child of the test below.
#[test]
fn a_process_that_moves_the_key() {
    let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
        return;
    };
    let keyring = FolderKeyring::new(&root.join("keyring"), Mood::Good);
    let moved = move_to_keyring_with(&root.join("Draggy"), MACHINE, &keyring);
    assert_eq!(moved, Ok(KeyPlace::Keyring));
}

#[test]
fn processes_that_move_at_the_same_time_keep_the_key() {
    let test_binary = std::env::current_exe().expect("test binary");
    let args = [
        "--exact",
        "secrets::key_file::move_tests::a_process_that_moves_the_key",
    ]
    .map(str::to_owned);
    for _ in 0..5 {
        let home = Home::new();
        let children: Vec<_> = (0..4)
            .map(|_| {
                let env = std::env::vars_os().chain([(CHILD.into(), home.root.path().into())]);
                spawn_task_blocking(&test_binary, &args, home.root.path(), env).expect("child")
            })
            .collect();
        for child in children {
            let output = child.wait_with_output().expect("child's end");
            let said = [output.stdout, output.stderr].concat();
            let said = String::from_utf8_lossy(&said);
            assert!(
                output.status.success() && said.contains("1 passed"),
                "{said}"
            );
        }
        assert_eq!(place(&home.data), KeyPlace::Keyring);
        home.assert_opens(&home.keyring(Mood::Good));
    }
}
