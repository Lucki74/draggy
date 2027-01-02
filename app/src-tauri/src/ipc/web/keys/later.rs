//! Keys that stayed stored though the person removed their entry, because the keystore would not open. They are
//! forgotten as soon as it opens, so that no later entry under the same name is given an old key.

use std::sync::{Mutex, MutexGuard, PoisonError};

use draggy_storage::Storage;

/// The owners whose keys are to be forgotten. Names only, never a value.
const KEY: &str = "keysToForget";

/// Held through a change of the list, so that no other change is lost.
static CHANGING: Mutex<()> = Mutex::new(());

fn changing() -> MutexGuard<'static, ()> {
    CHANGING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The list, and `None` when there may be one that could not be read.
fn listed(db: &Storage) -> Option<Vec<String>> {
    match db.get_value(KEY).ok()? {
        Some(text) => serde_json::from_str(&text).ok(),
        None => Some(Vec::new()),
    }
}

fn save(db: &Storage, owners: &[String]) -> bool {
    serde_json::to_string(owners).is_ok_and(|text| db.set_value(KEY, &text).is_ok())
}

/// Notes that the keys of `owner` are to be forgotten. False when that could not be saved.
pub fn note(db: &Storage, owner: &str) -> bool {
    let _changing = changing();
    let Some(mut owners) = listed(db) else {
        return false;
    };
    if owners.iter().any(|noted| noted == owner) {
        return true;
    }
    owners.push(owner.to_owned());
    save(db, &owners)
}

/// Takes `owner` off the list and says whether it was on it. `None` when it may still be on it.
fn unnote(db: &Storage, owner: &str) -> Option<bool> {
    let _changing = changing();
    let mut owners = listed(db)?;
    let before = owners.len();
    owners.retain(|noted| noted != owner);
    let noted = owners.len() != before;
    (!noted || save(db, &owners)).then_some(noted)
}

/// Saves something new under `owner`, which is off the list by then, or the new key would be forgotten with the old
/// one. It is noted again when the old key is still there because the save failed.
pub fn save_over(db: &Storage, owner: &str, save: impl FnOnce() -> bool) -> bool {
    let Some(noted) = unnote(db, owner) else {
        return false;
    };
    let saved = save();
    if !saved && noted {
        note(db, owner);
    }
    saved
}

/// Forgets the keys of everything on the list. What `forget` could not remove stays on it.
pub fn forget_noted(db: &Storage, mut forget: impl FnMut(&str) -> bool) {
    let _changing = changing();
    let Some(owners) = listed(db).filter(|owners| !owners.is_empty()) else {
        return;
    };
    let left: Vec<String> = owners.into_iter().filter(|owner| !forget(owner)).collect();
    save(db, &left);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Storage::open(dir.path()).expect("open");
        (dir, db)
    }

    fn forgotten(db: &Storage, works: bool) -> Vec<String> {
        let mut asked = Vec::new();
        forget_noted(db, |owner| {
            asked.push(owner.to_owned());
            works
        });
        asked
    }

    #[test]
    fn a_key_left_behind_is_forgotten_once_that_works() {
        let (_dir, db) = open();
        assert!(note(&db, "provider:openai"));
        assert!(note(&db, "provider:openai"));

        assert_eq!(forgotten(&db, false), ["provider:openai"]);
        assert_eq!(forgotten(&db, true), ["provider:openai"]);
        assert_eq!(forgotten(&db, true), [""; 0]);
    }

    #[test]
    fn a_new_key_under_the_same_name_is_not_forgotten() {
        let (_dir, db) = open();
        assert!(note(&db, "local-files"));
        assert!(note(&db, "oauth:docs"));

        assert!(save_over(&db, "local-files", || true));

        assert_eq!(forgotten(&db, true), ["oauth:docs"]);
    }

    #[test]
    fn a_save_that_failed_leaves_the_old_key_noted() {
        let (_dir, db) = open();
        assert!(note(&db, "local-files"));

        assert!(!save_over(&db, "local-files", || false));
        assert!(!save_over(&db, "local-notes", || false));

        assert_eq!(forgotten(&db, true), ["local-files"]);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_saved_over() {
        let (_dir, db) = open();
        db.set_value(KEY, "[\"local-files\"").expect("damaged");

        assert!(!note(&db, "oauth:docs"));
        assert!(!save_over(&db, "local-files", || panic!("it was saved")));
        assert_eq!(forgotten(&db, true), [""; 0]);

        assert_eq!(
            db.get_value(KEY).expect("read").as_deref(),
            Some("[\"local-files\"")
        );
        db.close();
        assert!(!note(&db, "oauth:docs"));
    }
}
